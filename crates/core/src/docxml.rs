//! DocxXML (Feishu/Lark document XML) ⇄ [`Document`].
//!
//! Parsing goes through a tiny DOM so unknown elements can be re-emitted
//! verbatim as [`BlockKind::Raw`] / [`Inline`].

use crate::model::*;
use anyhow::{Result, anyhow};
use std::fmt::Write as _;
use base64::Engine as _;
use quick_xml::Reader;
use quick_xml::events::Event;
use quick_xml::name::{QName, ResolveResult};
use quick_xml::reader::NsReader;
use std::collections::HashSet;

#[derive(Clone, Debug)]
enum Node {
    El(Element),
    Text(String),
}

#[derive(Clone, Debug)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

impl Element {
    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
}

fn parse_dom(xml: &str) -> Result<Vec<Node>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<Element> = vec![Element { name: "#root".into(), attrs: vec![], children: vec![] }];
    loop {
        match reader.read_event()? {
            Event::Start(e) => {
                stack.push(Element { name: name_of(e.name().as_ref()), attrs: attrs_of(&e)?, children: vec![] });
            }
            Event::Empty(e) => {
                let el = Element { name: name_of(e.name().as_ref()), attrs: attrs_of(&e)?, children: vec![] };
                stack.last_mut().unwrap().children.push(Node::El(el));
            }
            Event::End(_) => {
                let el = stack.pop().ok_or_else(|| anyhow!("unbalanced xml"))?;
                stack.last_mut().ok_or_else(|| anyhow!("unbalanced xml"))?.children.push(Node::El(el));
            }
            Event::Text(t) => {
                let s = t.unescape()?.into_owned();
                stack.last_mut().unwrap().children.push(Node::Text(s));
            }
            Event::CData(t) => {
                let s = String::from_utf8_lossy(&t.into_inner()).into_owned();
                stack.last_mut().unwrap().children.push(Node::Text(s));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() != 1 {
        return Err(anyhow!("unclosed element <{}>", stack.last().unwrap().name));
    }
    Ok(stack.pop().unwrap().children)
}

fn section_break_from_raw(raw: &str) -> Option<SectionBreak> {
    fn find(nodes: &[Node]) -> Option<SectionBreak> {
        for node in nodes {
            let Node::El(element) = node else { continue };
            if matches!(element.name.as_str(), "w:type" | "type") {
                return Some(SectionBreak::from_ooxml(element.attr("w:val").or_else(|| element.attr("val"))));
            }
            if let Some(kind) = find(&element.children) { return Some(kind); }
        }
        None
    }
    find(&parse_dom(raw).ok()?)
}

fn name_of(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn attrs_of(e: &quick_xml::events::BytesStart) -> Result<Vec<(String, String)>> {
    let mut out = vec![];
    for a in e.attributes() {
        let a = a?;
        out.push((name_of(a.key.as_ref()), a.unescape_value()?.into_owned()));
    }
    Ok(out)
}

// ---------------------------------------------------------------- parsing

pub fn parse(xml: &str) -> Result<Document> {
    let nodes = parse_dom(xml)?;
    fn validate_non_row_revision_attributes(nodes: &[Node], parent: &str) -> Result<()> {
        for node in nodes {
            if let Node::El(element) = node {
                parse_section_revision(element)?;
                parse_move_revision(element)?;
                if element.attr("move-revision").is_some() && !matches!(parent, "" | "document" | "doc" | "fragment") { anyhow::bail!("nested move revisions are unsupported"); }
                if element.attr("section-previous").is_some() && !matches!(parent, "" | "document" | "doc" | "fragment") { anyhow::bail!("nested section revisions are unsupported"); }
                for (name, _) in &element.attrs {
                    if matches!(name.rsplit(':').next(), Some("column-grid" | "column-revisions")) && (name.contains(':') || element.name != "table" || !matches!(parent, "" | "document" | "doc" | "fragment")) { anyhow::bail!("nested or orphan column revision metadata"); }
                }
                validate_non_row_revision_attributes(&element.children, &element.name)?;
            }
        }
        Ok(())
    }
    validate_non_row_revision_attributes(&nodes, "")?;
    fn validate_row_attributes(nodes: &[Node], accepts_rows: bool) -> Result<()> {
        for element in nodes.iter().filter_map(|node| if let Node::El(e) = node { Some(e) } else { None }) {
            let name = element.name.as_str();
            let known = is_block_tag(name)
                && !matches!(name, "markdown-source" | "whiteboard" | "sheet" | "task" | "chat_card" | "bookmark" | "html5-block" | "okr")
                && (name != "figure" || figure_source(element).is_some());
            if !known && !matches!(name,
                "document" | "doc" | "fragment" | "title" | "comments" | "comment" | "tracking" | "styles" | "page-break"
                | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" | "colgroup" | "col"
                | "br" | "b" | "strong" | "em" | "i" | "u" | "del" | "s" | "code" | "a" | "span" | "button"
            ) { continue; }
            if has_row_revision_attributes(element) && (name != "tr" || !accepts_rows) {
                anyhow::bail!("orphan table row revision metadata");
            }
            let rows = name == "table" || accepts_rows && matches!(name, "thead" | "tbody" | "tfoot");
            validate_row_attributes(&element.children, rows)?;
        }
        Ok(())
    }
    validate_row_attributes(&nodes, false)?;
    let mut doc = Document { blocks: vec![], ..Default::default() };
    let mut top = nodes;
    // Only known document wrappers may be unwrapped; unknown blocks keep their attributes.
    loop {
        let els: Vec<&Element> = top.iter().filter_map(|n| if let Node::El(e) = n { Some(e) } else { None }).collect();
        if els.len() == 1 && matches!(els[0].name.as_str(), "document" | "doc" | "fragment")
            && top.iter().all(|n| !matches!(n, Node::Text(t) if !t.trim().is_empty())) {
            top = els[0].children.clone();
        } else {
            break;
        }
    }
    for n in &top {
        if let Node::El(e) = n
            && e.name == "title"
        {
            doc.title = inline_text(&e.children)?;
            doc.icon = e.attr("icon").filter(|v| !v.is_empty()).map(str::to_string);
            doc.cover = e.attr("cover").filter(|v| !v.is_empty()).map(|src| Cover {
                src: src.to_string(),
                x: e.attr("cover-x").and_then(|v| v.parse().ok()).unwrap_or(0.),
                y: e.attr("cover-y").and_then(|v| v.parse().ok()).unwrap_or(0.),
            });
            continue;
        }
        if let Node::El(e) = n
            && e.name == "tracking"
        {
            doc.tracking.enabled = e.attr("enabled") == Some("true");
            if let Some(author) = e.attr("author") {
                doc.tracking.author = author.to_string();
            }
            continue;
        }
        // <styles defs="[…]"/>: 样式 definitions as JSON.
        if let Node::El(e) = n
            && e.name == "styles"
        {
            doc.styles = serde_json::from_str(e.attr("defs").unwrap_or("[]")).map_err(|_| anyhow!("invalid style definitions"))?;
            continue;
        }
        // <comments><comment id="…" author="…" date="…" resolved="true">…</comment></comments>
        if let Node::El(e) = n
            && e.name == "comments"
        {
            for c in &e.children {
                if let Node::El(ce) = c
                    && ce.name == "comment"
                {
                    doc.comments.push(Comment {
                        id: ce.attr("id").unwrap_or_default().to_string(),
                        author: ce.attr("author").unwrap_or_default().to_string(),
                        date: ce.attr("date").unwrap_or_default().to_string(),
                        text: inline_text(&ce.children)?.text,
                        resolved: ce.attr("resolved") == Some("true"),
                    });
                }
            }
            continue;
        }
        parse_block_node(n, &mut doc.blocks)?;
    }
    if doc.blocks.is_empty() {
        doc.blocks.push(Block::text(""));
    }
    fn validate_row_context(blocks: &[Block], top: bool) -> Result<()> {
        for block in blocks {
            if let BlockKind::Table(table) = &block.kind {
                if table.has_row_revisions() && !top && table.all_rows_revised().is_none() { anyhow::bail!("table row revisions require a top-level table"); }
                for cell in table.rows.iter().flatten() { validate_row_context(&cell.blocks, false)?; }
            }
            validate_row_context(&block.children, false)?;
        }
        Ok(())
    }
    validate_row_context(&doc.blocks, true)?;
    crate::column_revision::validate(&doc).map_err(anyhow::Error::msg)?;
    crate::move_revision::validate(&doc).map_err(anyhow::Error::msg)?;
    Ok(doc)
}

fn encode_xml_list(values: &[String]) -> String {
    base64::engine::general_purpose::STANDARD.encode(values.join("\0").as_bytes())
}

#[derive(Clone, Copy)]
enum OpaqueWordArtKind { Warp, Effect, EffectSet }

fn decode_xml_list(value: &str,kind:OpaqueWordArtKind) -> Result<Vec<String>> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(value)?;
    let value = String::from_utf8(bytes)?;
    if value.is_empty(){return Ok(Vec::new());}
    let values: Vec<_> = value.split('\0').map(str::to_string).collect();
    for xml in &values { validate_opaque_wordart_xml(xml,kind)?; }
    Ok(values)
}

fn validate_opaque_wordart_xml(xml: &str,kind:OpaqueWordArtKind) -> Result<()> {
    const LIMIT: usize = 4 * 1024 * 1024;
    const NAMESPACES: [(&str, &str); 7] = [
        ("w", "http://schemas.openxmlformats.org/wordprocessingml/2006/main"),
        ("a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
        ("w14", "http://schemas.microsoft.com/office/word/2010/wordml"),
        ("v", "urn:schemas-microsoft-com:vml"),
        ("wps", "http://schemas.microsoft.com/office/word/2010/wordprocessingShape"),
        ("wp", "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"),
        ("mc", "http://schemas.openxmlformats.org/markup-compatibility/2006"),
    ];
    if xml.is_empty() || xml.len() > LIMIT { return Err(anyhow!("invalid opaque WordArt XML length")); }
    fn check(reader: &NsReader<&[u8]>, name: QName<'_>, attribute: bool) -> Result<()> {
        let raw = std::str::from_utf8(name.as_ref())?;
        let prefix = raw.split_once(':').map_or("", |(prefix, _)| prefix);
        let (resolved, _) = if attribute { reader.resolve_attribute(name) } else { reader.resolve_element(name) };
        let namespace = match resolved {
            ResolveResult::Bound(namespace) => std::str::from_utf8(namespace.as_ref())?.to_owned(),
            ResolveResult::Unbound if prefix.is_empty() => String::new(),
            ResolveResult::Unbound | ResolveResult::Unknown(_) => return Err(anyhow!("unbound prefix in opaque WordArt XML")),
        };
        if let Some((_, expected)) = NAMESPACES.iter().find(|(canonical, _)| *canonical == prefix)
            && namespace.as_str() != *expected { return Err(anyhow!("rebound namespace prefix in opaque WordArt XML")); }
        if let Some((expected, _)) = NAMESPACES.iter().find(|(_, uri)| *uri == namespace)
            && !namespace.is_empty() && prefix != *expected
        { return Err(anyhow!("namespace alias in opaque WordArt XML")); }
        Ok(())
    }
    fn element_name(reader:&NsReader<&[u8]>,name:QName<'_>)->Result<(String,String,String)> {
        let raw=std::str::from_utf8(name.as_ref())?;let prefix=raw.split_once(':').map_or("",|(prefix,_)|prefix).to_string();
        let local=raw.rsplit(':').next().unwrap_or(raw).to_string();
        let (resolved,_)=reader.resolve_element(name);
        let namespace=match resolved {ResolveResult::Bound(namespace)=>std::str::from_utf8(namespace.as_ref())?.to_owned(),ResolveResult::Unbound if prefix.is_empty()=>String::new(),_=>return Err(anyhow!("unbound prefix in opaque WordArt XML"))};
        Ok((namespace,local,prefix))
    }
    fn attribute_name(reader:&NsReader<&[u8]>,name:QName<'_>)->Result<(String,String)> {
        let raw=std::str::from_utf8(name.as_ref())?;let prefix=raw.split_once(':').map_or("",|(prefix,_)|prefix).to_string();
        let local=raw.rsplit(':').next().unwrap_or(raw).to_string();
        let (resolved,_)=reader.resolve_attribute(name);
        let namespace=match resolved {ResolveResult::Bound(namespace)=>std::str::from_utf8(namespace.as_ref())?.to_owned(),ResolveResult::Unbound if prefix.is_empty()=>String::new(),_=>return Err(anyhow!("unbound prefix in opaque WordArt XML attribute"))};
        Ok((namespace,local))
    }
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().check_end_names = true;
    let mut depth = 0usize;
    let mut roots = 0usize;
    let mut elements = 0usize;
    let mut root:Option<(String,String,String)>=None;
    let mut effect_set_children_valid=true;
    loop {
        match reader.read_event()? {
            Event::Start(event) => {
                elements += 1;
                if depth==0 {roots+=1;root=Some(element_name(&reader,event.name())?);}
                if depth==1&&matches!(kind,OpaqueWordArtKind::EffectSet) {let (namespace,_,prefix)=element_name(&reader,event.name())?;effect_set_children_valid &= namespace=="http://schemas.microsoft.com/office/word/2010/wordml"&&prefix=="w14";}
                depth += 1;
                if elements > 250_000 || depth > 128 { return Err(anyhow!("opaque WordArt XML complexity limit exceeded")); }
                check(&reader, event.name(), false)?;
                let mut raw_names=HashSet::new();let mut expanded=HashSet::new();
                for attr in event.attributes() {
                    let attr = attr?;
                    let raw=std::str::from_utf8(attr.key.as_ref())?.to_string();
                    if !raw_names.insert(raw.clone()){return Err(anyhow!("duplicate opaque WordArt XML attribute"));}
                    attr.decode_and_unescape_value(reader.decoder())?;
                    if raw!="xmlns"&&!raw.starts_with("xmlns:") {
                        check(&reader,attr.key,true)?;
                        if !expanded.insert(attribute_name(&reader,attr.key)?){return Err(anyhow!("duplicate expanded opaque WordArt XML attribute"));}
                    }
                }
            }
            Event::Empty(event) => {
                elements += 1;
                if elements > 250_000 || depth >= 128 { return Err(anyhow!("opaque WordArt XML complexity limit exceeded")); }
                if depth==0 {roots+=1;root=Some(element_name(&reader,event.name())?);}
                if depth==1&&matches!(kind,OpaqueWordArtKind::EffectSet) {let (namespace,_,prefix)=element_name(&reader,event.name())?;effect_set_children_valid &= namespace=="http://schemas.microsoft.com/office/word/2010/wordml"&&prefix=="w14";}
                check(&reader, event.name(), false)?;
                let mut raw_names=HashSet::new();let mut expanded=HashSet::new();
                for attr in event.attributes() {
                    let attr = attr?;
                    let raw=std::str::from_utf8(attr.key.as_ref())?.to_string();
                    if !raw_names.insert(raw.clone()){return Err(anyhow!("duplicate opaque WordArt XML attribute"));}
                    attr.decode_and_unescape_value(reader.decoder())?;
                    if raw!="xmlns"&&!raw.starts_with("xmlns:") {
                        check(&reader,attr.key,true)?;
                        if !expanded.insert(attribute_name(&reader,attr.key)?){return Err(anyhow!("duplicate expanded opaque WordArt XML attribute"));}
                    }
                }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or_else(|| anyhow!("unbalanced opaque WordArt XML"))?,
            Event::DocType(_) => return Err(anyhow!("DTD is forbidden in opaque WordArt XML")),
            Event::Text(text) => {let value=text.unescape()?;if depth==0&&!value.trim().is_empty(){return Err(anyhow!("text outside opaque WordArt XML root"));}},
            Event::Eof => break,
            _ => {}
        }
    }
    if roots != 1 || depth != 0 { return Err(anyhow!("opaque WordArt XML must have exactly one root element")); }
    let (namespace,local,prefix)=root.ok_or_else(||anyhow!("opaque WordArt XML root is missing"))?;
    match kind {
        OpaqueWordArtKind::Warp if namespace=="http://schemas.openxmlformats.org/drawingml/2006/main"&&prefix=="a"&&matches!(local.as_str(),"prstTxWarp"|"custTxWarp")=>{},
        OpaqueWordArtKind::Effect if namespace=="http://schemas.microsoft.com/office/word/2010/wordml"&&prefix=="w14"=>{},
        OpaqueWordArtKind::EffectSet if namespace=="http://schemas.openxmlformats.org/wordprocessingml/2006/main"&&prefix=="w"&&local=="rPr"&&effect_set_children_valid=>{},
        _=>return Err(anyhow!("opaque WordArt XML root does not match its context")),
    }
    Ok(())
}

fn is_block_tag(name: &str) -> bool {
    if name=="markdown-source" {return true;}
    matches!(
        name,
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "h7" | "h8" | "h9" | "ul" | "ol" | "li"
            | "checkbox" | "blockquote" | "hr" | "pre" | "img" | "table" | "grid" | "column"
            | "callout" | "whiteboard" | "source" | "figure" | "sheet" | "task" | "chat_card"
            | "bookmark" | "html5-block" | "okr" | "sub-page-list" | "countdown" | "section"
            | "text-box" | "chart" | "index" | "page-break"
    )
}

/// Inline objects that may also stand alone as a top-level element (each
/// then becomes a paragraph of its own).
fn is_inline_object(name: &str) -> bool {
    name == "button"
}

fn parse_align(e: &Element) -> Align {
    match e.attr("align") {
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        Some("justify") => Align::Justify,
        _ => Align::Left,
    }
}

fn parse_block_node(n: &Node, out: &mut Vec<Block>) -> Result<()> {
    match n {
        Node::Text(t) => {
            // Stray top-level text: keep it as a paragraph unless whitespace.
            if !t.trim().is_empty() {
                out.push(Block::text(t.trim()));
            }
        }
        Node::El(e) => parse_block(e, out)?,
    }
    Ok(())
}

fn parse_blocks(children: &[Node]) -> Result<Vec<Block>> {
    let mut out = vec![];
    // Runs of inline content directly inside a container become a paragraph.
    let mut pending: Vec<Node> = vec![];
    let flush = |pending: &mut Vec<Node>, out: &mut Vec<Block>| -> Result<()> {
        if pending.iter().any(|n| match n {
            Node::Text(t) => !t.trim().is_empty(),
            Node::El(_) => true,
        }) {
            let mut b = Block::new(BlockKind::Text, inline_text(pending)?);
            trim_rich(&mut b.text);
            out.push(b);
        }
        pending.clear();
        Ok(())
    };
    for n in children {
        match n {
            Node::El(e) if is_block_tag(&e.name) || e.name == "title" => {
                flush(&mut pending, &mut out)?;
                parse_block(e, &mut out)?;
            }
            other => pending.push(other.clone()),
        }
    }
    flush(&mut pending, &mut out)?;
    Ok(out)
}

fn parse_block(e: &Element, out: &mut Vec<Block>) -> Result<()> {
    let name = e.name.as_str();
    let mut block = match name {
        // Blocks nested in a paragraph or heading are its (indented) children.
        "p" => {
            let (inline, nested) = split_inline_and_blocks(&e.children)?;
            Block::new(BlockKind::Text, inline_text(&inline)?).with_children(nested)
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "h7" | "h8" | "h9" => {
            let level = name[1..].parse().unwrap_or(1);
            let (inline, nested) = split_inline_and_blocks(&e.children)?;
            Block::new(BlockKind::Heading { level, seq_auto: e.attr("seq") == Some("auto") }, inline_text(&inline)?)
                .with_children(nested)
        }
        "ul" | "ol" => {
            for c in &e.children {
                if let Node::El(li) = c {
                    if li.name == "li" {
                        out.push(parse_li(li, name == "ol")?);
                    } else {
                        parse_block(li, out)?;
                    }
                }
            }
            return Ok(());
        }
        "li" => {
            out.push(parse_li(e, false)?);
            return Ok(());
        }
        "checkbox" => {
            let (inline, nested) = split_inline_and_blocks(&e.children)?;
            Block::new(BlockKind::Todo { done: e.attr("done") == Some("true") }, inline_text(&inline)?)
                .with_children(nested)
        }
        "blockquote" => Block::new(BlockKind::Quote, RichText::default()).with_children(non_empty(parse_blocks(&e.children)?)),
        "hr" => Block::new(BlockKind::Divider, RichText::default()),
        // 分节符: ours (task-30). Attrs carry the section's PageSetup; a
        // `sect` attr keeps the imported w:sectPr verbatim for docx export.
        "section" => {
            let mut setup = crate::page::PageSetup {
                paper: match e.attr("paper") {
                    Some("A3") => crate::page::Paper::A3,
                    Some("A5") => crate::page::Paper::A5,
                    Some("B5") => crate::page::Paper::B5,
                    Some("16K") => crate::page::Paper::K16,
                    Some("Letter") => crate::page::Paper::Letter,
                    Some("Legal") => crate::page::Paper::Legal,
                    _ => crate::page::Paper::A4,
                },
                portrait: e.attr("portrait") != Some("false"),
                margins: crate::page::Margins {
                    top: e.attr("margin-top").and_then(parse_px).unwrap_or(96.),
                    bottom: e.attr("margin-bottom").and_then(parse_px).unwrap_or(96.),
                    left: e.attr("margin-left").and_then(parse_px).unwrap_or(120.),
                    right: e.attr("margin-right").and_then(parse_px).unwrap_or(120.),
                    header: e.attr("margin-header").and_then(parse_px).unwrap_or(56.7),
                    footer: e.attr("margin-footer").and_then(parse_px).unwrap_or(66.1),
                },
                title_page: e.attr("title-page") == Some("true"),
                even_odd: e.attr("even-odd") == Some("true"),
                columns: e.attr("columns").map(serde_json::from_str::<crate::page::Columns>).transpose().map_err(|_| anyhow!("invalid section columns"))?.filter(|c| c.count > 1),
                borders: e.attr("page-borders").map(serde_json::from_str).transpose().map_err(|_| anyhow!("invalid page borders"))?,
                ..Default::default()
            };
            setup.custom_paper_mm = match (e.attr("paper-width-mm"), e.attr("paper-height-mm")) {
                (None, None) => None,
                (Some(w), Some(h)) => Some((
                    w.parse::<f32>().map_err(|_| anyhow!("invalid custom paper width"))?,
                    h.parse::<f32>().map_err(|_| anyhow!("invalid custom paper height"))?,
                )),
                _ => return Err(anyhow!("custom paper dimensions require both width and height")),
            };
            setup.validate_paper_size().map_err(anyhow::Error::msg)?;
            let mut raw = e.attr("sect").unwrap_or_default().to_string();
            let section_start = e.attr("section-start").map(|value| SectionBreak::from_ooxml(Some(value)))
                .or_else(|| section_break_from_raw(&raw)).unwrap_or_default();
            setup.section_start = section_start;
            // The stored page-attr block regenerates `raw`; an imported
            // docx's `sect` attr is kept until set_section_page clears it.
            for c in &e.children {
                let Node::El(hf) = c else { continue };
                let hdr = |name: &str| -> &str { hf.attr(name).unwrap_or_default() };
                let mut part = crate::page::HeaderFooter { page_number: hdr("page-number") == "true", align: hdr("align").to_string(), ..Default::default() };
                for child in &hf.children {
                    match child {
                        Node::Text(text) => part.text.push_str(text),
                        Node::El(image) if image.name == "image" => {
                            let crop = image.attr("crop").and_then(|value| {
                                let values: Vec<_> = value.split(',').filter_map(|v| v.parse::<f32>().ok()).collect();
                                (values.len() == 4).then(|| [values[0], values[1], values[2], values[3]])
                            });
                            part.images.push(crate::page::HeaderFooterImage {
                                offset: part.text.len(),
                                src: image.attr("src").unwrap_or_default().to_string(),
                                width: image.attr("width").and_then(parse_px),
                                height: image.attr("height").and_then(parse_px),
                                crop,
                            });
                        }
                        _ => {}
                    }
                }
                match hf.name.as_str() {
                    "header" => setup.header = part,
                    "footer" => setup.footer = part,
                    "header-even" => setup.header_even = part,
                    "footer-even" => setup.footer_even = part,
                    "header-first" => setup.header_first = Some(part),
                    "footer-first" => setup.footer_first = Some(part),
                    "w:sectPr" | "sectPr" if raw.is_empty() => raw = serialize_el(hf),
                    _ => {}
                }
            }
            let source_hf_refs = e.attr("source-hf-refs").map(serde_json::from_str::<SectionHeaderFooterRefs>).transpose()?.map(Box::new);
            Block::new(BlockKind::Section { setup: Box::new(setup), raw, source_hf_refs }, RichText::default())
        }
        // 分页符: ours, not DocxXML (FORMAT.md 本地扩展).
        "page-break" => Block::new(BlockKind::PageBreak, RichText::default()),
        "sub-page-list" => Block::new(BlockKind::SubPageList, RichText::default()),
        "countdown" => {
            let d = Countdown::default();
            let num = |k: &str| e.attr(k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            let cd = Countdown {
                duration: e.attr("duration").and_then(|v| v.parse().ok()).unwrap_or(0.),
                start: e.attr("start-time").and_then(|v| v.parse().ok()).unwrap_or(0),
                notify: e.attr("notify") != Some("false"),
                color: e.attr("color").filter(|c| COUNTDOWN_COLORS.iter().any(|k| k.eq_ignore_ascii_case(c))).map(|c| c.to_ascii_uppercase()).unwrap_or(d.color),
                by_date: e.attr("timing") == Some("date"),
                dhms: [num("days"), num("hours"), num("minutes"), num("seconds")],
                date: e.attr("date").unwrap_or_default().to_string(),
                time: e.attr("time").unwrap_or_default().to_string(),
            };
            Block::new(BlockKind::Countdown(cd), RichText::default())
        }
        "pre" => {
            let code_el = e.children.iter().find_map(|n| match n {
                Node::El(c) if c.name == "code" => Some(c),
                _ => None,
            });
            let text = match code_el {
                Some(c) => code_text(&c.children),
                None => code_text(&e.children),
            };
            Block::new(
                BlockKind::Code {
                    lang: crate::lang::from_token(e.attr("lang").unwrap_or("")),
                    caption: e.attr("caption").map(str::to_string),
                    wrap: e.attr("wrap") == Some("true"),
                },
                RichText::plain(text),
            )
        }
        "img" => {
            let (kind, src) = ["path", "href", "src"]
                .iter()
                .find_map(|k| e.attr(k).map(|v| (k.to_string(), v.to_string())))
                .unwrap_or(("src".into(), String::new()));
            Block::new(
                BlockKind::Image {
                    src_kind: kind,
                    src,
                    width: e.attr("width").and_then(|v| v.parse().ok()),
                    height: e.attr("height").and_then(|v| v.parse().ok()),
                    caption: e.attr("caption").filter(|c| !c.is_empty()).map(str::to_string),
                    crop: e.attr("crop").and_then(parse_crop),
                    wrap: wrap_of(e.attr("wrap")),
                },
                RichText::default(),
            )
        }
        "callout" => Block::new(
            BlockKind::Callout {
                emoji: e.attr("emoji").unwrap_or("💡").to_string(),
                bg: e.attr("background-color").map(|s| ColorName(s.into())),
                border: e.attr("border-color").map(|s| ColorName(s.into())),
                text_color: e.attr("text-color").map(|s| ColorName(s.into())),
            },
            RichText::default(),
        )
        .with_children(non_empty(parse_blocks(&e.children)?)),
        "grid" => {
            let mut cols = vec![];
            for c in e.children.iter().filter_map(|n| match n { Node::El(c) if c.name == "column" => Some(c), _ => None }) {
                let ratio = c.attr("width-ratio").and_then(|v| v.parse().ok()).unwrap_or(0.5);
                cols.push(Block::new(BlockKind::Column { ratio }, RichText::default())
                    .with_children(non_empty(parse_blocks(&c.children)?)));
            }
            Block::new(BlockKind::Grid, RichText::default()).with_children(cols)
        }
        "table" => Block::new(BlockKind::Table(parse_table(e)?), RichText::default()),
        // <text-box shape w h fill stroke wrap><inline/></text-box> (task-35):
        // the block's own `text` is the box body.
        "text-box" => {
            validate_wordart_attributes(e)?;
            let warp_xml = e.attr("art-warp-xml").map(|value|decode_xml_list(value,OpaqueWordArtKind::Warp)).transpose()?.unwrap_or_default();
            if warp_xml.len() > 1 { return Err(anyhow!("text-box contains multiple opaque WordArt warps")); }
            let opaque_effect_xml = e.attr("art-effects-xml").map(|value|decode_xml_list(value,OpaqueWordArtKind::Effect)).transpose()?.unwrap_or_default();
            let opaque_empty_effect_runs=e.attr("art-empty-effect-runs").map(|value|decode_xml_list(value,OpaqueWordArtKind::EffectSet)).transpose()?.unwrap_or_default();
            let emit_native_empty_effects=e.attr("art-native-empty-effects")==Some("true");
            let t = crate::model::TextBox {
                shape: crate::model::BoxShape::of(e.attr("shape").unwrap_or("rect")),
                w: e.attr("width").and_then(parse_px),
                h: e.attr("height").and_then(parse_px),
                fill: e.attr("fill").map(|s| ColorName(s.into())),
                stroke: e.attr("stroke").map(|s| ColorName(s.into())),
                stroke_w: e.attr("stroke-width").and_then(parse_px).unwrap_or(1.),
                wrap: wrap_of(e.attr("wrap")),
                pos: (e.attr("pos-x").and_then(parse_px).unwrap_or(0.), e.attr("pos-y").and_then(parse_px).unwrap_or(0.)),
                vertical: e.attr("text-direction") == Some("tb-rl"),
                word_art: (e.attr("art-fill").is_some() || e.attr("art-style-present").is_some() || !warp_xml.is_empty() || !opaque_effect_xml.is_empty() || !opaque_empty_effect_runs.is_empty() || emit_native_empty_effects).then(|| WordArt {
                    fill: ColorName(e.attr("art-fill").unwrap_or("blue").into()),
                    outline: e.attr("art-outline").map(|s| ColorName(s.into())),
                    outline_width: e.attr("art-outline-width").and_then(parse_px).unwrap_or(1.),
                    shadow: e.attr("art-shadow") == Some("true"),
                    font_size: e.attr("art-size").and_then(parse_px).unwrap_or(32.),
                    gradient:e.attr("art-gradient").map(|s|ColorName(s.into())),
                    warp:e.attr("art-warp").and_then(WordArtWarp::of).unwrap_or_default(),
                    warp_amount:e.attr("art-warp-amount").and_then(parse_px),
                    warp_shift:e.attr("art-warp-shift").and_then(parse_px).unwrap_or(0.),
                    glow:e.attr("art-glow").map(|s|ColorName(s.into())),
                    reflection:e.attr("art-reflection")==Some("true"),
                    style_present:e.attr("art-style-present")!=Some("false"),
                    opaque_warp_xml:warp_xml.first().cloned(),
                    opaque_effect_xml,
                    opaque_empty_effect_runs,
                    emit_native_empty_effects,
                }),
            };
            Block::new(BlockKind::TextBox(t), inline_text(&e.children)?)
        }
        "chart" => Block::new(BlockKind::Chart(Box::new(parse_chart(e)?)), RichText::default()),
        "source" => Block::new(BlockKind::File(file_of(e, FileView::Card)), RichText::default()),
        "figure" if figure_source(e).is_some() => {
            let view = if e.attr("view-type").is_some_and(|v| v.eq_ignore_ascii_case("preview")) { FileView::Preview } else { FileView::Card };
            Block::new(BlockKind::File(file_of(figure_source(e).unwrap_or(e), view)), RichText::default())
        }
        _ if is_inline_object(name) => Block::new(BlockKind::Text, inline_text(std::slice::from_ref(&Node::El(e.clone())))?),
        _ => Block::new(BlockKind::Raw { tag: e.name.clone(), xml: serialize_el(e) }, RichText::default()),
    };
    block.align = parse_align(e);
    block.para = Paragraph {
        indent_first: e.attr("indent-first").and_then(parse_px).unwrap_or(0.),
        indent_left: e.attr("indent-left").and_then(parse_px).unwrap_or(0.),
        indent_right: e.attr("indent-right").and_then(parse_px).unwrap_or(0.),
        line_spacing: e.attr("line-spacing").and_then(|v| v.parse().ok()).unwrap_or(0.),
        absolute_line_spacing: parse_absolute_line_spacing(e)?,
        space_before: e.attr("space-before").and_then(parse_px).unwrap_or(0.),
        space_after: e.attr("space-after").and_then(parse_px).unwrap_or(0.),
    };
    // Images are centred by default.
    if e.name == "img" && e.attr("align").is_none() {
        block.align = Align::Center;
    }
    block.folded = e.attr("folded") == Some("true");
    block.ext = e.attr("para-ext").map(serde_json::from_str::<crate::model::ParaExt>).transpose().map_err(|_| anyhow!("invalid paragraph extension"))?.filter(|x| *x != Default::default()).map(Box::new);
    block.bg = parse_bg(e, &block.kind);
    block.paragraph_mark = parse_tracked_attrs(e, "pmark");
    block.paragraph_format_revision = parse_paragraph_format_revision(e);
    block.section_revision = parse_section_revision(e)?;
    if let Some(revision) = &block.section_revision
        && let BlockKind::Section { setup, .. } = &block.kind
        && (!crate::docx::section_revision_stories_supported(setup) || !crate::docx::section_revision_same_stories(setup, &revision.previous))
    { anyhow::bail!("section history changes header or footer stories"); }
    block.move_revision = parse_move_revision(e)?;
    out.push(block);
    Ok(())
}

fn non_empty(mut v: Vec<Block>) -> Vec<Block> {
    if v.is_empty() {
        v.push(Block::text(""));
    }
    v
}

fn parse_section_revision(element: &Element) -> Result<Option<SectionRevision>> {
    let names = ["section-id", "section-author", "section-date", "section-previous", "section-raw"];
    if element.attrs.iter().any(|(name, _)| name.starts_with("section-") && name != "section-start" && !names.contains(&name.as_str())) { anyhow::bail!("unknown section revision metadata"); }
    if !names.iter().any(|name| element.attr(name).is_some()) { return Ok(None); }
    if element.name != "section" || names.iter().any(|name| element.attrs.iter().filter(|(key, _)| key == name).count() != 1) {
        anyhow::bail!("orphan or incomplete section revision metadata");
    }
    let setup: crate::page::PageSetup = serde_json::from_str(element.attr("section-previous").unwrap())?;
    if serde_json::to_string(&setup)? != element.attr("section-previous").unwrap() { anyhow::bail!("noncanonical previous section setup"); }
    let raw = element.attr("section-raw").unwrap();
    if !crate::docx::section_prior_supported(&setup, raw)
        || !crate::docx::import::section_current_supported(element.attr("sect").unwrap_or_default())
    { anyhow::bail!("unsupported section revision state"); }
    for name in ["margin-top", "margin-bottom", "margin-left", "margin-right", "margin-header", "margin-footer"] {
        if element.attr(name).is_some_and(|value| value.parse::<f32>().ok().is_none_or(|value| !value.is_finite() || value < 0.)) {
            anyhow::bail!("invalid revised section margin");
        }
    }
    Ok(Some(SectionRevision { metadata: RevisionMetadata { id: element.attr("section-id").unwrap().into(), author: element.attr("section-author").unwrap().into(), date: element.attr("section-date").unwrap().into() }, previous: Box::new(setup), raw: raw.into() }))
}

fn parse_move_revision(element: &Element) -> Result<Option<MoveRevision>> {
    if element.attrs.iter().any(|(name, _)| name.rsplit(':').next().unwrap_or(name).starts_with("move-") && name != "move-revision") { anyhow::bail!("unknown move revision attribute"); }
    let Some(raw) = element.attr("move-revision") else { return Ok(None) };
    if element.name != "p" || element.attrs.iter().filter(|(name, _)| name == "move-revision").count() != 1 { anyhow::bail!("orphan move revision metadata"); }
    let revision: MoveRevision = serde_json::from_str(raw)?;
    if serde_json::to_string(&revision)? != raw { anyhow::bail!("noncanonical move revision metadata"); }
    Ok(Some(revision))
}

fn parse_li(li: &Element, ordered: bool) -> Result<Block> {
    let (inline, mut nested) = split_inline_and_blocks(&li.children)?;
    // A <li> whose only content is a <p> uses the paragraph's text.
    let mut text = inline_text(&inline)?;
    if text.is_empty()
        && let Some(first) = nested.first()
        && matches!(first.kind, BlockKind::Text)
    {
        text = nested.remove(0).into_data().text;
    }
    let kind = if ordered {
        let seq = li.attr("seq").and_then(|s| s.parse().ok());
        BlockKind::Ordered { seq }
    } else {
        BlockKind::Bullet
    };
    let mut b = Block::new(kind, text);
    b.align = parse_align(li);
    b.folded = li.attr("folded") == Some("true");
    b.bg = parse_bg(li, &b.kind);
    b.para = Paragraph {
        indent_first: li.attr("indent-first").and_then(parse_px).unwrap_or(0.),
        indent_left: li.attr("indent-left").and_then(parse_px).unwrap_or(0.),
        indent_right: li.attr("indent-right").and_then(parse_px).unwrap_or(0.),
        line_spacing: li.attr("line-spacing").and_then(|v| v.parse().ok()).unwrap_or(0.),
        absolute_line_spacing: parse_absolute_line_spacing(li)?,
        space_before: li.attr("space-before").and_then(parse_px).unwrap_or(0.),
        space_after: li.attr("space-after").and_then(parse_px).unwrap_or(0.),
    };
    b.children = nested;
    b.paragraph_mark = parse_tracked_attrs(li, "pmark");
    b.paragraph_format_revision = parse_paragraph_format_revision(li);
    b.ext = li.attr("para-ext").map(serde_json::from_str::<crate::model::ParaExt>).transpose().map_err(|_| anyhow!("invalid paragraph extension"))?.filter(|x| *x != Default::default()).map(Box::new);
    Ok(b)
}

fn parse_tracked_attrs(e: &Element, prefix: &str) -> Option<crate::model::Tracked> {
    let kind = match e.attr(prefix)? { "ins" => crate::model::TrackKind::Ins, "del" => crate::model::TrackKind::Del, _ => return None };
    Some(crate::model::Tracked {
        kind,
        id: e.attr(&format!("{prefix}-id")).unwrap_or_default().into(),
        author: e.attr(&format!("{prefix}-author")).unwrap_or_default().into(),
        date: e.attr(&format!("{prefix}-date")).unwrap_or_default().into(),
    })
}

fn parse_revision_metadata(e: &Element, prefix: &str) -> crate::model::RevisionMetadata {
    crate::model::RevisionMetadata {
        id: e.attr(&format!("{prefix}-id")).unwrap_or_default().into(),
        author: e.attr(&format!("{prefix}-author")).unwrap_or_default().into(),
        date: e.attr(&format!("{prefix}-date")).unwrap_or_default().into(),
    }
}

fn parse_paragraph_format_revision(e: &Element) -> Option<crate::model::ParagraphFormatRevision> {
    (e.attr("pformat-track") == Some("true")).then(|| crate::model::ParagraphFormatRevision {
        metadata: parse_revision_metadata(e, "pformat"),
        previous: crate::model::ParagraphFormat {
            align: match e.attr("pformat-old-align") { Some("center") => Align::Center, Some("right") => Align::Right, Some("justify") => Align::Justify, _ => Align::Left },
            bg: e.attr("pformat-old-bg").map(|v| ColorName(v.into())),
            para: Paragraph {
                indent_first: e.attr("pformat-old-indent-first").and_then(parse_px).unwrap_or(0.),
                indent_left: e.attr("pformat-old-indent-left").and_then(parse_px).unwrap_or(0.),
                indent_right: e.attr("pformat-old-indent-right").and_then(parse_px).unwrap_or(0.),
                line_spacing: e.attr("pformat-old-line-spacing").and_then(|v| v.parse().ok()).unwrap_or(0.),
                absolute_line_spacing: e.attr("pformat-old-line-rule").zip(e.attr("pformat-old-line-twips")).and_then(|(rule, value)| AbsoluteLineSpacing::parse(rule, value)),
                space_before: e.attr("pformat-old-space-before").and_then(parse_px).unwrap_or(0.),
                space_after: e.attr("pformat-old-space-after").and_then(parse_px).unwrap_or(0.),
            },
        },
    })
}

/// A block background; a callout's own `background-color` is its fill.
fn parse_bg(e: &Element, kind: &BlockKind) -> Option<ColorName> {
    e.attr("background-color").filter(|_| kind.takes_bg()).map(|s| ColorName(s.into()))
}

fn bg_attr(b: &Block) -> String {
    match &b.bg {
        Some(c) if b.kind.takes_bg() => format!(" background-color=\"{}\"", esc_attr(&c.0)),
        _ => String::new(),
    }
}

fn revision_metadata_attrs(prefix: &str, metadata: &crate::model::RevisionMetadata) -> String {
    format!(" {prefix}-id=\"{}\" {prefix}-author=\"{}\" {prefix}-date=\"{}\"", esc_attr(&metadata.id), esc_attr(&metadata.author), esc_attr(&metadata.date))
}

fn block_revision_attrs(b: &Block) -> String {
    let mut out = String::new();
    if let Some(t) = &b.paragraph_mark {
        out.push_str(&format!(" pmark=\"{}\"", if t.kind == crate::model::TrackKind::Ins { "ins" } else { "del" }));
        out.push_str(&format!(" pmark-id=\"{}\" pmark-author=\"{}\" pmark-date=\"{}\"", esc_attr(&t.id), esc_attr(&t.author), esc_attr(&t.date)));
    }
    if let Some(r) = &b.paragraph_format_revision {
        out.push_str(" pformat-track=\"true\"");
        out.push_str(&revision_metadata_attrs("pformat", &r.metadata));
        let p = &r.previous;
        out.push_str(&format!(" pformat-old-align=\"{}\"", match p.align { Align::Left => "left", Align::Center => "center", Align::Right => "right", Align::Justify => "justify" }));
        if let Some(bg) = &p.bg { out.push_str(&format!(" pformat-old-bg=\"{}\"", esc_attr(&bg.0))); }
        for (name, value) in [("indent-first", p.para.indent_first), ("indent-left", p.para.indent_left), ("indent-right", p.para.indent_right), ("space-before", p.para.space_before), ("space-after", p.para.space_after), ("line-spacing", p.para.line_spacing)] {
            if value != 0. { out.push_str(&format!(" pformat-old-{name}=\"{}\"", fmt_num(value))); }
        }
        if let Some(spacing) = p.para.absolute_line_spacing { out.push_str(&format!(" pformat-old-line-rule=\"{}\" pformat-old-line-twips=\"{}\"", spacing.rule(), spacing.twips())); }
    }
    out
}

fn split_inline_and_blocks(children: &[Node]) -> Result<(Vec<Node>, Vec<Block>)> {
    // A `<source>` inside a paragraph is an inline attachment (文本视图).
    let is_block = |n: Option<&Node>| matches!(n, Some(Node::El(e)) if is_block_tag(&e.name) && e.name != "source");
    let mut inline = vec![];
    let mut blocks = vec![];
    for (i, n) in children.iter().enumerate() {
        match n {
            Node::El(e) if is_block(Some(n)) => parse_block(e, &mut blocks)?,
            // Spaces before or between nested blocks are layout: table cells
            // keep the indentation but not the newlines.
            Node::Text(t) if is_block(children.get(i + 1)) => {
                inline.push(Node::Text(t.trim_end_matches([' ', '\t']).to_string()));
            }
            Node::Text(t) if !blocks.is_empty() && t.trim().is_empty() => {}
            other => inline.push(other.clone()),
        }
    }
    Ok((inline, blocks))
}

fn column_json<T: serde::de::DeserializeOwned + serde::Serialize>(source: &str) -> Result<T> {
    let decoded = serde_json::from_str(source)?;
    if serde_json::to_value(&decoded)? != serde_json::from_str::<serde_json::Value>(source)? { anyhow::bail!("unsupported column revision metadata"); }
    Ok(decoded)
}

fn parse_table(e: &Element) -> Result<Table> {
    let mut col_widths = vec![];
    let mut col_aligns = vec![];
    let mut rows: Vec<Vec<TableCell>> = vec![];
    let mut row_revisions = vec![];
    let mut header_rows;
    fn contains_revised_row(e: &Element) -> bool {
        (e.name == "tr" && has_row_revision_attributes(e))
            || e.children.iter().any(|n| matches!(n, Node::El(child) if contains_revised_row(child)))
    }
    fn rows_of<'a>(e: &'a Element, out: &mut Vec<(&'a Element, bool)>, head: bool) -> Result<()> {
        for n in &e.children {
            if let Node::El(c) = n {
                match c.name.as_str() {
                    "thead" => rows_of(c, out, true)?,
                    "tbody" | "tfoot" => rows_of(c, out, false)?,
                    "tr" => out.push((c, head)),
                    _ if contains_revised_row(c) => anyhow::bail!("table row revision is wrapped in unsupported markup"),
                    _ => {}
                }
            }
        }
        Ok(())
    }
    for n in &e.children {
        if let Node::El(c) = n
            && c.name == "colgroup"
        {
            for col in &c.children {
                if let Node::El(col) = col {
                    let w = col.attr("width").and_then(|v| v.trim_end_matches("px").parse().ok()).unwrap_or(100.0);
                    let span: usize = col.attr("span").and_then(|v| v.parse().ok()).unwrap_or(1);
                    let align=match col.attr("align") {Some("left")=>Some(Align::Left),Some("center")=>Some(Align::Center),Some("right")=>Some(Align::Right),Some("justify")=>Some(Align::Justify),_=>None};
                    for _ in 0..span.max(1) {
                        col_widths.push(w);
                        col_aligns.push(align);
                    }
                }
            }
        }
    }
    let mut trs = vec![];
    rows_of(e, &mut trs, false)?;
    let column_grid: Option<ColumnGrid> = e.attr("column-grid").map(column_json).transpose()?;
    let column_revisions: Vec<Option<ColumnRevision>> = e.attr("column-revisions").map(column_json).transpose()?.unwrap_or_else(|| vec![None; col_widths.len()]);
    if column_grid.is_some() || column_revisions.iter().any(Option::is_some) {
        if column_grid.is_none() || e.attr("column-revisions").is_none() || column_revisions.len() != col_widths.len() || trs.is_empty()
            || trs.iter().any(|(row, _)| {
                let cells: Vec<_> = row.children.iter().filter_map(|node| match node { Node::El(element) if matches!(element.name.as_str(), "td" | "th") => Some(element), _ => None }).collect();
                cells.len() != col_widths.len() || cells.iter().any(|cell| ["colspan", "rowspan"].iter().any(|name| cell.attr(name).is_some()))
            })
        { anyhow::bail!("column history requires an exact rectangular grid"); }
    } else if e.attr("column-grid").is_some() || e.attr("column-revisions").is_some() { anyhow::bail!("empty column revision metadata"); }
    // Place cells by HTML occupancy: each cell takes the next free slot of
    // its row; the slots its spans cover become `TableCell::covered`.
    let mut taken: Vec<Vec<bool>> = vec![];
    // Per row: whether it sits in <thead>, is all <th>, starts with <th>.
    let mut kinds: Vec<(bool, bool, bool)> = vec![];
    for (r, (tr, head)) in trs.iter().enumerate() {
        row_revisions.push(parse_row_revision(tr)?);
        if rows.len() <= r {
            rows.resize_with(r + 1, Vec::new);
            taken.resize_with(r + 1, Vec::new);
        }
        // A row whose first slot a cell above covers counts as starting with <th>
        // when that cell does (checked through the row that holds it).
        let (mut all_th, mut any) = (true, false);
        let mut first_th = taken[r].first().copied().unwrap_or(false);
        let mut c = 0;
        for n in &tr.children {
            if let Node::El(td) = n
                && (td.name == "td" || td.name == "th")
            {
                while taken[r].get(c).copied().unwrap_or(false) {
                    c += 1;
                }
                if c == 0 {
                    first_th = td.name == "th";
                }
                all_th &= td.name == "th";
                any = true;
                let colspan: usize = td.attr("colspan").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
                let rowspan: usize = td.attr("rowspan").and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, trs.len() - r);
                for rr in r..r + rowspan {
                    if rows.len() <= rr {
                        taken.resize_with(rr + 1, Vec::new);
                        rows.resize_with(rr + 1, Vec::new);
                    }
                    for cc in c..c + colspan {
                        if taken[rr].len() <= cc {
                            taken[rr].resize(cc + 1, false);
                        }
                        taken[rr][cc] = true;
                        if rows[rr].len() <= cc {
                            rows[rr].resize_with(cc + 1, TableCell::covered);
                        }
                    }
                }
                rows[r][c] = TableCell {
                    blocks: non_empty(parse_blocks(&td.children)?),
                    bg: td.attr("background-color").map(|s| ColorName(s.into())),
                    border: td.attr("border-color").map(|s| ColorName(s.into())),
                    valign: td.attr("vertical-align").map(str::to_string),
                    colspan: colspan as u32,
                    rowspan: rowspan as u32,
                    vertical: td.attr("text-direction") == Some("tb-rl"),
                };
                c += colspan;
            }
        }
        kinds.push((*head, any && all_th, first_th));
    }
    header_rows = kinds.iter().take_while(|k| k.0).count();
    // A bare all-<th> first row is a header; inside an explicit <tbody> it is
    // a 标题列 (a one-column table with header_col).
    let tbody = e.children.iter().any(|n| matches!(n, Node::El(c) if c.name == "tbody"));
    if header_rows == 0 && !tbody && kinds.first().is_some_and(|k| k.1) {
        header_rows = 1;
    }
    let body = &kinds[header_rows.min(kinds.len())..];
    let header_col = !body.is_empty() && body.iter().all(|k| k.2);
    let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    while col_widths.len() < ncols {
        col_widths.push(Table::DEFAULT_WIDTH);
    }
    if col_aligns.iter().all(Option::is_none) {col_aligns.clear();}
    // Slots nothing claimed (ragged rows) become empty cells.
    for (r, row) in rows.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            if cell.is_covered() && !taken[r].get(c).copied().unwrap_or(false) {
                *cell = TableCell::empty();
            }
        }
    }
    if rows.len() != row_revisions.len() {
        if row_revisions.iter().any(Option::is_some) { anyhow::bail!("table row revision metadata is not aligned with rows"); }
        row_revisions.resize(rows.len(), None);
    }
    let mut t = Table { column_grid, column_revisions, col_widths, col_aligns, header_rows, header_col, row_revisions, rows };
    if (t.has_column_revisions() || t.column_grid.is_some()) && !t.column_revision_shape_valid() { anyhow::bail!("invalid table column revision"); }
    if t.has_row_revisions() && !t.row_revision_shape_valid() {
        anyhow::bail!("table row revisions require a nonmerged rectangular table, unmarked headers and an unaffected baseline row");
    }
    t.repair();
    Ok(t)
}

fn has_row_revision_attributes(e: &Element) -> bool {
    ["row-change", "row-id", "row-author", "row-date"].iter().any(|name| e.attr(name).is_some())
}

fn parse_row_revision(e: &Element) -> Result<Option<Tracked>> {
    let Some(kind) = e.attr("row-change") else {
        if has_row_revision_attributes(e) { anyhow::bail!("table row revision metadata lacks a change kind"); }
        return Ok(None);
    };
    let kind = match kind {
        "ins" => TrackKind::Ins,
        "del" => TrackKind::Del,
        _ => anyhow::bail!("unsupported table row revision kind"),
    };
    Ok(Some(Tracked {
        kind,
        id: e.attr("row-id").unwrap_or_default().to_string(),
        author: e.attr("row-author").unwrap_or_default().to_string(),
        date: e.attr("row-date").unwrap_or_default().to_string(),
    }))
}

#[cfg(test)]
mod row_revision_tests {
    use super::*;

    #[test]
    fn table_row_revision_attributes_preserve_opaque_markup() {
        let raw = r#"<plugin-widget row-id="record-8"><p row-change="plugin-value">opaque</p></plugin-widget>"#;
        let inline = r#"<plugin-field row-id="record-9"/>"#;
        let xml = format!("<document>{raw}<p>A{inline}B</p></document>");
        let saved = serialize(&parse(&xml).expect("opaque metadata must not be parsed as a table row revision"));
        assert!(saved.contains(raw), "{saved}");
        assert!(saved.contains(inline), "{saved}");
        assert!(parse(&saved).is_ok());
    }

    #[test]
    fn table_row_revision_attributes_refuse_rows_hidden_by_wrappers() {
        let baseline = "<tr><td><p>baseline</p></td></tr>";
        let tracked = r#"<tr row-change="del" row-id="42"><td><p>retained</p></td></tr>"#;
        for xml in [
            format!("<table>{baseline}<plugin-rows>{tracked}</plugin-rows></table>"),
            format!("<table><tbody>{baseline}<plugin-rows>{tracked}</plugin-rows></tbody></table>"),
        ] {
            assert!(parse(&xml).is_err(), "wrapped tracked row would be lost: {xml}");
        }
        let opaque = format!("<plugin-preview>{tracked}</plugin-preview>");
        let cell = format!("<table><tr><td>{opaque}</td></tr></table>");
        for xml in [opaque.clone(), cell] {
            assert!(serialize(&parse(&xml).unwrap()).contains(&opaque));
        }
    }

    #[test]
    fn table_row_revisions_docxml_round_trip_twice_and_reject_unsafe_shapes() {
        let row = |attrs: &str, text: &str| format!("<tr{attrs}><td><p>{text}</p></td></tr>");
        let wrap = |rows: &str| format!("<table><colgroup><col width=\"100\"/></colgroup><tbody>{rows}</tbody></table>");
        let baseline = row("", "baseline");
        let inserted = row(" row-change=\"ins\" row-id=\"\" row-author=\"Ada\" row-date=\"2026-02-03T04:06:00Z\"", "inserted");
        let distinct = row(" row-change=\"ins\" row-id=\"42\" row-author=\"Grace\" row-date=\"2026-02-03T04:06:01Z\"", "distinct");
        for kind in ["ins", "del"] {
        let mut doc = parse(&wrap(&format!("{baseline}{inserted}{distinct}")).replace("row-change=\"ins\"", &format!("row-change=\"{kind}\""))).unwrap();
        for _ in 0..2 {
            let xml = serialize(&doc);
            assert!(xml.contains(&format!("<tr row-change=\"{kind}\" row-id=\"\"")), "{xml}");
            doc = parse(&xml).unwrap();
            let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!() };
            assert_eq!(table.row_revisions.len(), 3);
            assert_eq!(table.row_revisions[1].as_ref().unwrap().id, "");
            assert_eq!(table.row_revisions[2].as_ref().unwrap().id, "42");
            assert_eq!(table.rows[1][0].blocks[0].text.text, "inserted");
        }
        }
        for bad in [
            "<p row-change=\"ins\">orphan</p>".into(),
            wrap(&format!("{baseline}{inserted}{}", row(" row-change=\"del\"", "mixed"))),
            wrap(&format!("{inserted}{}", row(" row-change=\"del\"", "mixed"))),
            wrap(&format!("{baseline}{}", row(" row-change=\"move\"", "bad"))),
            wrap(&format!("{baseline}{}", row(" row-id=\"42\"", "orphan"))),
            format!("<blockquote>{}</blockquote>", wrap(&format!("{baseline}{inserted}"))),
            format!("<table><thead>{inserted}</thead><tbody>{baseline}</tbody></table>"),
            wrap(&format!("{baseline}<tr row-change=\"ins\"><td colspan=\"2\"><p>merged</p></td></tr>")),
        ] { assert!(parse(&bad).is_err(), "{bad}"); }
        // A table new as a whole can be of any shape, and anywhere.
        for whole in [
            wrap(&inserted),
            format!("<blockquote>{}</blockquote>", wrap(&format!("{inserted}{distinct}"))),
            format!("<table><thead>{inserted}</thead><tbody>{distinct}</tbody></table>"),
            wrap(&format!("<tr><td>{}</td></tr>", wrap(&inserted))),
            "<table><tbody><tr row-change=\"ins\" row-id=\"3\"><td colspan=\"2\"><p>merged</p></td></tr><tr row-change=\"ins\" row-id=\"3\"><td><p>a</p></td><td><p>b</p></td></tr></tbody></table>".into(),
        ] {
            let once = serialize(&parse(&whole).unwrap_or_else(|e| panic!("{e} {whole}")));
            assert_eq!(once.matches("row-change=\"ins\"").count(), whole.matches("row-change=\"ins\"").count(), "{once}");
            assert_eq!(serialize(&parse(&once).unwrap()), once);
        }
        let ordinary = parse("<table><tr><td rowspan=\"2\"><p>implicit row</p></td></tr></table>").unwrap();
        let BlockKind::Table(table) = &ordinary.blocks[0].kind else { panic!() };
        assert_eq!(table.rows[0][0].blocks[0].text.text, "implicit row");
        assert!(table.row_revisions_aligned());
    }
}

/// The `<source>` of a `<figure>`.
fn figure_source(e: &Element) -> Option<&Element> {
    e.children.iter().find_map(|n| match n {
        Node::El(c) if c.name == "source" => Some(c),
        _ => None,
    })
}

fn file_of(e: &Element, view: FileView) -> FileBlock {
    let (src_kind, src) = ["path", "token"]
        .iter()
        .find_map(|k| e.attr(k).map(|v| (k.to_string(), v.to_string())))
        .unwrap_or(("path".into(), String::new()));
    let name = e.attr("name").map(str::to_string).unwrap_or_else(|| {
        // A local path names itself.
        if src_kind == "path" { src.rsplit('/').next().unwrap_or_default().to_string() } else { String::new() }
    });
    FileBlock { src_kind, src, name, view }
}

fn source_xml(f: &FileBlock) -> String {
    let kind = if f.src_kind == "token" { "token" } else { "path" };
    format!("<source {kind}=\"{}\" name=\"{}\"/>", esc_attr(&f.src), esc_attr(&f.name))
}

/// An inline object of `kind`, with its canonical element.
pub fn to_inline(kind: InlineKind) -> Inline {
    let xml = match &kind {
        InlineKind::Equation(src) => format!("<latex>{}</latex>", esc(src)),
        InlineKind::File(f) => source_xml(f),
        InlineKind::Button(b) => {
            let mut xml = format!("<button action=\"{}\"", b.action.name());
            if b.action == ButtonAction::OpenLink && !b.src.is_empty() {
                xml.push_str(&format!(" src=\"{}\"", esc_attr(&b.src)));
            }
            if !b.color.is_empty() {
                xml.push_str(&format!(" background-color=\"{}\"", esc_attr(&b.color)));
            }
            xml.push_str(&format!(">{}</button>", esc(&b.text)));
            xml
        }
        InlineKind::Reminder(r) => {
            let mut xml = format!("<time expire-time=\"{}\" notify-time=\"{}\" should-notify=\"{}\"", r.expire, r.notify, r.should_notify);
            if r.whole_day {
                xml.push_str(" is-whole-day=\"true\"");
            }
            xml.push_str(&format!(">{}</time>", esc(&r.label(" "))));
            xml
        }
        InlineKind::DocLink(l) => format!("<cite type=\"doc\" doc-id=\"{}\" file-type=\"docx\">{}</cite>", esc_attr(&l.id), esc(&l.title)),
        InlineKind::Note(n) => {
            let tag = if n.end { "endnote" } else { "footnote" };
            let mut inner = String::new();
            write_inline(&n.body, &mut inner);
            format!("<{tag}>{inner}</{tag}>")
        }
        InlineKind::Other { tag } => format!("<{tag}/>"),
    };
    // Read back, so that both halves are exactly what a reload will give.
    match parse_dom(&xml).ok().and_then(|n| n.into_iter().next()) {
        Some(Node::El(e)) => match inline_of(&e) { Ok(inline) => inline, Err(_) => Inline { kind, xml } },
        _ => Inline { kind, xml },
    }
}

/// An inline element read from a file: kept verbatim, understood if we can.
fn inline_of(e: &Element) -> Result<Inline> {
    let kind = match e.name.as_str() {
        "latex" => Some(InlineKind::Equation(code_text(&e.children))),
        // The attachment, as a card (its view once turned back into a block).
        "source" => Some(InlineKind::File(file_of(e, FileView::Card))),
        "button" => {
            let action = match e.attr("action") {
                Some("DuplicatePage") => ButtonAction::DuplicatePage,
                Some("FollowPage") => ButtonAction::FollowPage,
                _ => ButtonAction::OpenLink,
            };
            Some(InlineKind::Button(InlineButton {
                text: inline_text(&e.children)?.plain_text(),
                action,
                src: e.attr("src").unwrap_or_default().to_string(),
                color: e.attr("background-color").unwrap_or(BUTTON_DEFAULT_COLOR).to_string(),
            }))
        }
        "time" => reminder_of(e).map(InlineKind::Reminder),
        "cite" if e.attr("type") == Some("doc") => {
            e.attr("doc-id").map(|id| InlineKind::DocLink(InlineDocLink { id: id.to_string(), title: code_text(&e.children) }))
        }
        // <footnote>…rich…</footnote>: imported docx notes keep their raw
        // w: XML (Other); ours and edited notes are inline text.
        "footnote" | "endnote" if !e.children.iter().any(|n| matches!(n, Node::El(c) if c.name.starts_with("w:"))) => {
            Some(InlineKind::Note(crate::model::NoteBody { end: e.name == "endnote", body: inline_text(&e.children)? }))
        }
        _ => None,
    };
    Ok(Inline { kind: kind.unwrap_or_else(|| InlineKind::Other { tag: e.name.clone() }), xml: serialize_el(e) })
}

fn reminder_of(e: &Element) -> Option<InlineReminder> {
    let expire: i64 = e.attr("expire-time")?.trim().parse().ok()?;
    let notify = e.attr("notify-time").and_then(|v| v.trim().parse().ok()).unwrap_or(expire);
    let whole_day = match e.attr("is-whole-day") {
        Some(v) => v == "true",
        None => {
            let (_, _, _, h, mi) = crate::time::civil(expire.max(0) as u64 / 1000);
            (h, mi) == (23, 59)
        }
    };
    Some(InlineReminder { expire, notify, should_notify: e.attr("should-notify") != Some("false"), whole_day })
}

/// What an export can show for an element we keep verbatim: its text
/// content, and the first link-like attribute (`href`, `url`, `src`, ...).
pub fn raw_summary(xml: &str) -> (String, Option<String>) {
    let Ok(nodes) = parse_dom(xml) else { return (String::new(), None) };
    let link = nodes.iter().find_map(|n| match n {
        Node::El(e) => ["href", "url", "src", "link"].iter().find_map(|k| e.attr(k)).map(str::to_string),
        Node::Text(_) => None,
    });
    (code_text(&nodes).trim().to_string(), link)
}

fn code_text(nodes: &[Node]) -> String {
    let mut s = String::new();
    for n in nodes {
        match n {
            Node::Text(t) => s.push_str(t),
            Node::El(e) if e.name == "br" => s.push('\n'),
            Node::El(e) => s.push_str(&code_text(&e.children)),
        }
    }
    s
}

fn inline_text(nodes: &[Node]) -> Result<RichText> {
    let mut out = RichText::default();
    walk_inline(nodes, &Marks::default(), &mut out)?;
    Ok(out)
}

fn walk_inline(nodes: &[Node], marks: &Marks, out: &mut RichText) -> Result<()> {
    for n in nodes {
        match n {
            Node::Text(t) => {
                // Source formatting (a newline plus indentation) is not
                // content; <br/> is, and so are plain edge spaces.
                // Trailing: from the first newline after the text on.
                let ws = |c: char| c.is_ascii_whitespace();
                let body_end = t.trim_end_matches(ws).len();
                let t = &t[..t[body_end..].find('\n').map_or(t.len(), |k| body_end + k)];
                // Leading: up to the last newline before the text.
                let body_start = t.len() - t.trim_start_matches(ws).len();
                let t = t[t[..body_start].rfind('\n').map_or(0, |k| k + 1)..].replace(['\n', '\r'], "");
                out.push(&t, marks.clone());
            }
            Node::El(e) => {
                let mut m = marks.clone();
                match e.name.as_str() {
                    "br" => {
                        out.push("\n", marks.clone());
                        continue;
                    }
                    "b" | "strong" => m.bold = true,
                    "em" | "i" => m.italic = true,
                    "u" => m.underline = true,
                    "del" | "s" => m.strike = true,
                    "code" => m.code = true,
                    "a" if e.attr("type") != Some("url-preview") || e.attr("href").is_some() => {
                        m.link = e.attr("href").map(str::to_string);
                    }
                    "span" => {
                        if let Some(c) = e.attr("text-color") {
                            m.text_color = Some(ColorName(c.into()));
                        }
                        if let Some(c) = e.attr("background-color") {
                            m.bg_color = Some(ColorName(c.into()));
                        }
                        // M3 rich-text fields (our own attributes, FORMAT.md 本地扩展).
                        m.size = e.attr("size").and_then(|v| v.parse().ok()).filter(|v: &f32| *v > 0.);
                        m.font = e.attr("font").map(str::to_string).filter(|f| !f.is_empty());
                        m.color_hex = e.attr("color").and_then(parse_hex);
                        m.vert = match e.attr("vert") {
                            Some("sup") => Some(Vert::Superscript),
                            Some("sub") => Some(Vert::Subscript),
                            _ => None,
                        };
                        // 修订 track="ins"/"del" (+author/date): w:ins/w:del's
                        // DocxXML shape — a span attr, not a tag, so <del>
                        // stays pure strike.
                        if let Some(t) = e.attr("track") {
                            let kind = match t { "ins" => Some(crate::model::TrackKind::Ins), "del" => Some(crate::model::TrackKind::Del), _ => None };
                            if let Some(kind) = kind {
                                m.tracked = Some(crate::model::Tracked {
                                    kind,
                                    id: e.attr("track-id").unwrap_or_default().to_string(),
                                    author: e.attr("track-author").unwrap_or_default().to_string(),
                                    date: e.attr("track-date").unwrap_or_default().to_string(),
                                });
                            }
                        }
                        if e.attr("format-track") == Some("true") {
                            let mut previous = Marks::default();
                            previous.bold = e.attr("format-old-bold") == Some("true");
                            previous.set_regular(e.attr("format-old-regular") == Some("true"));
                            previous.italic = e.attr("format-old-italic") == Some("true");
                            previous.underline = e.attr("format-old-underline") == Some("true");
                            previous.strike = e.attr("format-old-strike") == Some("true");
                            previous.code = e.attr("format-old-code") == Some("true");
                            previous.text_color = e.attr("format-old-text-color").map(|v| ColorName(v.into()));
                            previous.bg_color = e.attr("format-old-bg-color").map(|v| ColorName(v.into()));
                            previous.size = e.attr("format-old-size").and_then(|v| v.parse().ok());
                            previous.font = e.attr("format-old-font").map(str::to_string);
                            previous.color_hex = e.attr("format-old-color").and_then(parse_hex);
                            let (spacing, combine) = (e.attr("format-old-spacing").and_then(|v| v.parse().ok()), e.attr("format-old-combine") == Some("true"));
                            previous.ext_mut(|e| { e.spacing = spacing; e.combine = combine; });
                            previous.vert = match e.attr("format-old-vert") { Some("sup") => Some(Vert::Superscript), Some("sub") => Some(Vert::Subscript), _ => None };
                            m.format_revision = Some(crate::model::RunFormatRevision { metadata: parse_revision_metadata(e, "format"), previous: Box::new(previous) });
                        }
                        if let Some(value)=e.attr("wordart-effects") {m.word_art_effect_xml=Some(decode_xml_list(value,OpaqueWordArtKind::Effect)?);}
                        if let Some(value) = e.attr("ext") { m.ext = Some(Box::new(serde_json::from_str(value).map_err(|_| anyhow!("invalid character extension"))?)).filter(|x| **x != crate::model::MarkExt::default()); }
                    }
                    // <comment id="c1">…</comment>: a 批注 anchor around text.
                    // Only `id` marks the run; the note body lives in the
                    // top-level <comments> list.
                    "comment" if e.attr("id").is_some() => {
                        m.comment = e.attr("id").map(str::to_string);
                    }
                    _ => {
                        // Inline objects (equations, mentions, ...) are one U+FFFC
                        // each, carrying their element verbatim.
                        m.inline = Some(inline_of(e)?);
                        out.push("\u{fffc}", m);
                        continue;
                    }
                }
                walk_inline(&e.children, &m, out)?;
            }
        }
    }
    Ok(())
}

fn trim_rich(t: &mut RichText) {
    let start = t.text.len() - t.text.trim_start_matches([' ', '\t']).len();
    let end = t.text.trim_end_matches([' ', '\t']).len();
    if start > 0 || end < t.text.len() {
        *t = t.slice(start..end.max(start));
    }
}

// ---------------------------------------------------------------- serialization

pub fn serialize(doc: &Document) -> String {
    let mut s = String::new();
    s.push_str("<title");
    if let Some(icon) = &doc.icon {
        s.push_str(&format!(" icon=\"{}\"", esc_attr(icon)));
    }
    if let Some(c) = &doc.cover {
        s.push_str(&format!(" cover=\"{}\"", esc_attr(&c.src)));
        if c.x != 0. {
            s.push_str(&format!(" cover-x=\"{}\"", c.x));
        }
        if c.y != 0. {
            s.push_str(&format!(" cover-y=\"{}\"", c.y));
        }
    }
    s.push('>');
    write_inline(&doc.title, &mut s);
    s.push_str("</title>\n");
    if doc.tracking != crate::model::TrackSettings::default() {
        s.push_str(&format!("<tracking enabled=\"{}\" author=\"{}\"/>\n", doc.tracking.enabled, esc_attr(&doc.tracking.author)));
    }
    // 批注 list right after the title; absent entirely when empty so files
    // without comments keep their byte layout.
    if !doc.comments.is_empty() {
        s.push_str("<comments>\n");
        for c in &doc.comments {
            s.push_str(&format!("<comment id=\"{}\"", esc_attr(&c.id)));
            if !c.author.is_empty() {
                s.push_str(&format!(" author=\"{}\"", esc_attr(&c.author)));
            }
            if !c.date.is_empty() {
                s.push_str(&format!(" date=\"{}\"", esc_attr(&c.date)));
            }
            if c.resolved {
                s.push_str(" resolved=\"true\"");
            }
            s.push_str(&format!(">{}</comment>\n", esc(&c.text)));
        }
        s.push_str("</comments>\n");
    }
    if !doc.styles.is_empty() {
        s.push_str(&format!("<styles defs=\"{}\"/>\n", esc_attr(&serde_json::to_string(&doc.styles).unwrap())));
    }
    write_blocks(&doc.blocks, &mut s, 0);
    s
}

thread_local! {
    /// Writing a table cell, whose blocks go on one line: content newlines
    /// (code, raw elements) are written as `&#10;` so that dropping the
    /// layout newlines afterwards leaves them alone.
    static IN_CELL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let in_cell = IN_CELL.get();
    for c in s.chars() {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '&' => o.push_str("&amp;"),
            '\n' if in_cell => o.push_str("&#10;"),
            _ => o.push(c),
        }
    }
    o
}

fn esc_attr(s: &str) -> String {
    esc(s).replace('"', "&quot;")
}

/// 段落属性 as attributes on the block tag (only non-default ones).
fn parse_absolute_line_spacing(e: &Element) -> Result<Option<AbsoluteLineSpacing>> {
    match (e.attr("line-rule"), e.attr("line-twips")) {
        (None, None) => Ok(None),
        (Some(rule), Some(value)) => AbsoluteLineSpacing::parse(rule, value).map(Some).ok_or_else(|| anyhow!("unsupported absolute line spacing")),
        _ => Err(anyhow!("incomplete absolute line spacing")),
    }
}

fn para_attr(b: &Block) -> String {
    let p = b.para;
    let mut out = String::new();
    for (name, value) in [
        ("indent-first", p.indent_first),
        ("indent-left", p.indent_left),
        ("indent-right", p.indent_right),
        ("space-before", p.space_before),
        ("space-after", p.space_after),
    ] {
        if value != 0. {
            out.push_str(&format!(" {name}=\"{}\"", fmt_num(value)));
        }
    }
    if p.line_spacing != 0. {
        out.push_str(&format!(" line-spacing=\"{}\"", fmt_num(p.line_spacing)));
    }
    if let Some(spacing) = p.absolute_line_spacing { out.push_str(&format!(" line-rule=\"{}\" line-twips=\"{}\"", spacing.rule(), spacing.twips())); }
    // 样式 / 段落边框 / 制表位 / 首字下沉 ride as one JSON attribute.
    if let Some(ext) = &b.ext { out.push_str(&format!(" para-ext=\"{}\"", esc_attr(&serde_json::to_string(ext).unwrap()))); }
    out
}

/// `#RRGGBB` (or bare hex) → u32; also used by the writer's 字体对话框.
pub fn parse_hex_public(v: &str) -> Option<u32> {
    parse_hex(v)
}

/// `#RRGGBB` (or bare hex) → u32.
fn parse_hex(v: &str) -> Option<u32> {
    let h = v.trim().trim_start_matches('#');
    (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

/// `12` / `12px` / `12.5` → f32.
fn parse_px(v: &str) -> Option<f32> {
    v.trim().trim_end_matches("px").parse().ok()
}

fn validate_wordart_attributes(e: &Element) -> Result<()> {
    const ATTRS: [&str; 16] = ["art-fill", "art-outline", "art-outline-width", "art-shadow", "art-size", "art-gradient", "art-warp", "art-warp-amount", "art-warp-shift", "art-glow", "art-reflection", "art-warp-xml", "art-effects-xml", "art-empty-effect-runs", "art-style-present", "art-native-empty-effects"];
    fn number(e: &Element, name: &str, min: f32, max: f32) -> Result<Option<f32>> {
        let Some(raw) = e.attr(name) else { return Ok(None); };
        let value = parse_px(raw).filter(|value| value.is_finite() && *value >= min && *value <= max)
            .ok_or_else(|| anyhow!("艺术字数值无效或超出支持范围 / Invalid or out-of-range WordArt number: {name}={raw}"))?;
        Ok(Some(value))
    }
    fn art_size(e: &Element) -> Result<Option<f32>> {
        let Some(raw) = e.attr("art-size") else { return Ok(None); };
        let value = parse_px(raw).filter(|value| value.is_finite() && (*value >= 2. / 1.5 || *value == 1.333_f32) && *value <= 3276. / 1.5)
            .ok_or_else(|| anyhow!("艺术字数值无效或超出支持范围 / Invalid or out-of-range WordArt number: art-size={raw}"))?;
        Ok(Some(value))
    }
    let art_attrs: Vec<_> = e.attrs.iter().filter(|(name, _)| name.starts_with("art-")).collect();
    for (name, _) in &art_attrs {
        if !ATTRS.contains(&name.as_str()) {
            return Err(anyhow!("不支持的艺术字属性 / Unsupported WordArt attribute: {name}"));
        }
    }
    if art_attrs.iter().any(|(name, _)| !matches!(name.as_str(), "art-warp-xml" | "art-effects-xml" | "art-empty-effect-runs" | "art-style-present" | "art-native-empty-effects")) && e.attr("art-fill").is_none() {
        return Err(anyhow!("艺术字属性缺少 art-fill / WordArt attributes require art-fill"));
    }
    for name in ["art-fill", "art-outline", "art-gradient", "art-glow"] {
        if e.attr(name).is_some_and(str::is_empty) {
            return Err(anyhow!("艺术字颜色属性不能为空 / WordArt color attributes must not be empty: {name}"));
        }
    }
    if let Some(warp) = e.attr("art-warp") {
        if warp == "textPlain" {
            return Err(anyhow!("无法证明 textPlain 与 textNoShape 等价 / textPlain is not proven equivalent to textNoShape"));
        }
        if !matches!(warp, "textNoShape" | "textCurveUp" | "textCurveDown" | "textWave1" | "textInflate" | "textDeflate") {
            return Err(anyhow!("未知艺术字变形 / Unknown WordArt warp: {warp}"));
        }
    }
    for name in ["art-shadow", "art-reflection", "art-style-present", "art-native-empty-effects"] {
        if e.attr(name).is_some_and(|value| !matches!(value, "true" | "false")) {
            return Err(anyhow!("艺术字布尔属性无效 / Invalid WordArt boolean attribute: {name}"));
        }
    }
    number(e, "art-outline-width", 0., u32::MAX as f32 / 9525.)?;
    art_size(e)?;
    let amount = number(e, "art-warp-amount", 0., i32::MAX as f32 / 100000.)?;
    let shift = number(e, "art-warp-shift", i32::MIN as f32 / 100000., i32::MAX as f32 / 100000.)?;
    let warp = e.attr("art-warp").and_then(WordArtWarp::of).unwrap_or_default();
    if let Some(amount) = amount && amount > warp.adjustment().1 {
        return Err(anyhow!("艺术字变形调整值超出支持范围 / WordArt warp adjustment exceeds the supported range"));
    }
    if let Some(shift) = shift && ((warp == WordArtWarp::Wave && !(-0.1..=0.1).contains(&shift)) || (warp != WordArtWarp::Wave && shift != 0.)) {
        return Err(anyhow!("艺术字变形位移超出支持范围 / WordArt warp shift exceeds the supported range"));
    }
    Ok(())
}

fn align_attr(a: Align) -> &'static str {
    match a {
        Align::Left => "",
        Align::Center => " align=\"center\"",
        Align::Right => " align=\"right\"",
        Align::Justify => " align=\"justify\"",
    }
}

fn indent(s: &mut String, depth: usize) {
    // A cell's blocks go on one line, unindented (older files indented them; the reader still drops that).
    if IN_CELL.get() {
        return;
    }
    for _ in 0..depth {
        s.push_str("  ");
    }
}

fn write_blocks(blocks: &[Block], s: &mut String, depth: usize) {
    let mut i = 0;
    while i < blocks.len() {
        let b = &blocks[i];
        match &b.kind {
            BlockKind::Bullet | BlockKind::Ordered { .. } => {
                let ordered = matches!(b.kind, BlockKind::Ordered { .. });
                let tag = if ordered { "ol" } else { "ul" };
                indent(s, depth);
                s.push_str(&format!("<{tag}>\n"));
                while i < blocks.len() && matches!(blocks[i].kind, BlockKind::Ordered { .. }) == ordered && blocks[i].kind.is_list() && !matches!(blocks[i].kind, BlockKind::Todo { .. }) {
                    let li = &blocks[i];
                    indent(s, depth + 1);
                    let seq = match li.kind {
                        BlockKind::Ordered { seq: Some(n) } => format!(" seq=\"{n}\""),
                        _ => String::new(),
                    };
                    s.push_str(&format!("<li{seq}{}{}{}{}{}>", align_attr(li.align), bg_attr(li), folded_attr(li.folded), para_attr(li), block_revision_attrs(li)));
                    write_inline(&li.text, s);
                    // An empty item's first child paragraph would be read
                    // back as the item's own text (parse_li); spell it out.
                    if li.text.is_empty() && li.children.first().is_some_and(|c| matches!(c.kind, BlockKind::Text)) {
                        s.push_str("<p></p>");
                    }
                    if !li.children.is_empty() {
                        s.push('\n');
                        write_blocks(&li.children, s, depth + 2);
                        indent(s, depth + 1);
                    }
                    s.push_str("</li>\n");
                    i += 1;
                }
                indent(s, depth);
                s.push_str(&format!("</{tag}>\n"));
                continue;
            }
            _ => write_block(b, s, depth),
        }
        i += 1;
    }
}

/// Text, heading, list and todo blocks remember being folded.
fn folded_attr(folded: bool) -> &'static str {
    if folded { " folded=\"true\"" } else { "" }
}

/// Inline content, then nested children, then the closing tag.
fn write_text_with_children(b: &Block, close: &str, s: &mut String, depth: usize) {
    write_inline(&b.text, s);
    if !b.children.is_empty() {
        s.push('\n');
        write_blocks(&b.children, s, depth + 1);
        indent(s, depth);
    }
    s.push_str(close);
    s.push('\n');
}

fn write_block(b: &Block, s: &mut String, depth: usize) {
    indent(s, depth);
    let mut al = format!("{}{}{}{}", align_attr(b.align), bg_attr(b), para_attr(b), block_revision_attrs(b));
    if let Some(revision) = &b.move_revision { al.push_str(&format!(" move-revision=\"{}\"", esc_attr(&serde_json::to_string(revision).unwrap()))); }
    let fo = folded_attr(b.folded && b.kind.has_text());
    match &b.kind {
        BlockKind::Text => {
            s.push_str(&format!("<p{al}{fo}>"));
            write_text_with_children(b, "</p>", s, depth);
        }
        BlockKind::Heading { level, seq_auto } => {
            let seq = if *seq_auto { " seq=\"auto\"" } else { "" };
            s.push_str(&format!("<h{level}{seq}{al}{fo}>"));
            write_text_with_children(b, &format!("</h{level}>"), s, depth);
        }
        BlockKind::Todo { done } => {
            s.push_str(&format!("<checkbox done=\"{done}\"{al}{fo}>"));
            write_inline(&b.text, s);
            if !b.children.is_empty() {
                s.push('\n');
                write_blocks(&b.children, s, depth + 1);
                indent(s, depth);
            }
            s.push_str("</checkbox>\n");
        }
        BlockKind::Bullet | BlockKind::Ordered { .. } => unreachable!("handled by write_blocks"),
        BlockKind::Code { lang, caption, wrap } => {
            s.push_str(&format!("<pre lang=\"{}\"", esc_attr(&crate::lang::to_token(lang))));
            if let Some(c) = caption {
                s.push_str(&format!(" caption=\"{}\"", esc_attr(c)));
            }
            if *wrap {
                s.push_str(" wrap=\"true\"");
            }
            s.push_str("><code>");
            s.push_str(&esc(&b.text.text));
            s.push_str("</code></pre>\n");
        }
        BlockKind::Quote => {
            s.push_str(&format!("<blockquote{}>\n", bg_attr(b)));
            write_blocks(&b.children, s, depth + 1);
            indent(s, depth);
            s.push_str("</blockquote>\n");
        }
        BlockKind::Callout { emoji, bg, border, text_color } => {
            s.push_str(&format!("<callout emoji=\"{}\"", esc_attr(emoji)));
            if let Some(c) = bg {
                s.push_str(&format!(" background-color=\"{}\"", esc_attr(&c.0)));
            }
            if let Some(c) = border {
                s.push_str(&format!(" border-color=\"{}\"", esc_attr(&c.0)));
            }
            if let Some(c) = text_color {
                s.push_str(&format!(" text-color=\"{}\"", esc_attr(&c.0)));
            }
            s.push_str(">\n");
            write_blocks(&b.children, s, depth + 1);
            indent(s, depth);
            s.push_str("</callout>\n");
        }
        BlockKind::Divider => s.push_str(&format!("<hr{}/>\n", block_revision_attrs(b))),
        BlockKind::PageBreak => s.push_str(&format!("<page-break{}/>\n", block_revision_attrs(b))),
        BlockKind::SubPageList => s.push_str("<sub-page-list/>\n"),
        BlockKind::Countdown(c) => {
            s.push_str(&format!(
                "<countdown duration=\"{}\" start-time=\"{}\" notify=\"{}\" color=\"{}\" timing=\"{}\"",
                fmt_num(c.duration as f32),
                c.start,
                c.notify,
                esc_attr(&c.color),
                if c.by_date { "date" } else { "duration" }
            ));
            if c.dhms != [0; 4] {
                let [d, h, m, sec] = c.dhms;
                s.push_str(&format!(" days=\"{d}\" hours=\"{h}\" minutes=\"{m}\" seconds=\"{sec}\""));
            }
            if !c.date.is_empty() {
                s.push_str(&format!(" date=\"{}\" time=\"{}\"", esc_attr(&c.date), esc_attr(&c.time)));
            }
            s.push_str("/>\n");
        }
        BlockKind::File(f) => {
            let view = if f.view == FileView::Preview { "Preview" } else { "Card" };
            s.push_str(&format!("<figure view-type=\"{view}\"{al}>{}</figure>\n", source_xml(f)));
        }
        BlockKind::Image { src_kind, src, width, height, caption, crop, wrap } => {
            s.push_str(&format!("<img {}=\"{}\"", src_kind, esc_attr(src)));
            if let Some(w) = width {
                s.push_str(&format!(" width=\"{}\"", fmt_num(*w)));
            }
            if let Some(h) = height {
                s.push_str(&format!(" height=\"{}\"", fmt_num(*h)));
            }
            if let Some(c) = caption.as_ref().filter(|c| !c.is_empty()) {
                s.push_str(&format!(" caption=\"{}\"", esc_attr(c)));
            }
            if let Some(c) = crop {
                let v: Vec<String> = c.iter().map(|x| format!("{}", (x * 10000.).round() / 10000.)).collect();
                s.push_str(&format!(" crop=\"{}\"", v.join(",")));
            }
            if let Some(w) = wrap {
                s.push_str(&format!(" wrap=\"{}\"", wrap_name(*w)));
            }
            // Written even when left: a missing align reads as centred.
            s.push_str(match b.align {
                Align::Left => " align=\"left\"",
                Align::Center => " align=\"center\"",
                Align::Right => " align=\"right\"",
                Align::Justify => " align=\"justify\"",
            });
            s.push_str(&block_revision_attrs(b));
            s.push_str("/>\n");
        }
        BlockKind::Table(t) => write_table(t, b.ext.as_deref(), s, depth),
        BlockKind::Grid => {
            s.push_str("<grid>\n");
            for col in &b.children {
                let ratio = if let BlockKind::Column { ratio } = col.kind { ratio } else { 0.5 };
                indent(s, depth + 1);
                s.push_str(&format!("<column width-ratio=\"{}\">\n", fmt_num(ratio)));
                write_blocks(&col.children, s, depth + 2);
                indent(s, depth + 1);
                s.push_str("</column>\n");
            }
            indent(s, depth);
            s.push_str("</grid>\n");
        }
        BlockKind::Column { ratio } => {
            s.push_str(&format!("<column width-ratio=\"{}\">\n", fmt_num(*ratio)));
            write_blocks(&b.children, s, depth + 1);
            indent(s, depth);
            s.push_str("</column>\n");
        }
        BlockKind::Raw { xml, .. } => {
            if IN_CELL.get() {
                s.push_str(&xml.replace('\n', "&#10;"));
            } else {
                s.push_str(xml);
            }
            s.push('\n');
        }
        BlockKind::Section { setup, raw, source_hf_refs } => {
            // 分节符: paper/orient/margins/flags + the 4 header/footer
            // children (only when set); `sect` carries the imported
            // w:sectPr verbatim until the page dialog clears it.
            let paper = match setup.paper {
                crate::page::Paper::A4 => "A4",
                crate::page::Paper::A3 => "A3",
                crate::page::Paper::A5 => "A5",
                crate::page::Paper::B5 => "B5",
                crate::page::Paper::K16 => "16K",
                crate::page::Paper::Letter => "Letter",
                crate::page::Paper::Legal => "Legal",
            };
            s.push_str(&format!("<section paper=\"{paper}\"", ));
            if let Some((w, h)) = setup.custom_paper_mm {
                s.push_str(&format!(" paper-width-mm=\"{}\" paper-height-mm=\"{}\"", w, h));
            }
            if !setup.section_start.is_next_page() {
                s.push_str(&format!(" section-start=\"{}\"", setup.section_start.ooxml()));
            }
            if let Some(revision) = &b.section_revision {
                for (name, value) in [("section-id", revision.metadata.id.clone()), ("section-author", revision.metadata.author.clone()), ("section-date", revision.metadata.date.clone()), ("section-previous", serde_json::to_string(&revision.previous).unwrap()), ("section-raw", revision.raw.clone())] {
                    s.push_str(&format!(" {name}=\"{}\"", esc_attr(&value).replace('\n', "&#10;").replace('\r', "&#13;").replace('\t', "&#9;")));
                }
            }
            if !setup.portrait {
                s.push_str(" portrait=\"false\"");
            }
            for (k, v) in [("margin-top", setup.margins.top), ("margin-bottom", setup.margins.bottom), ("margin-left", setup.margins.left), ("margin-right", setup.margins.right), ("margin-header", setup.margins.header), ("margin-footer", setup.margins.footer)] {
                s.push_str(&format!(" {k}=\"{}\"", fmt_num(v)));
            }
            if setup.title_page {
                s.push_str(" title-page=\"true\"");
            }
            if setup.even_odd {
                s.push_str(" even-odd=\"true\"");
            }
            // 分栏 / 页面边框 ride as JSON like `source-hf-refs`.
            if let Some(c) = &setup.columns { s.push_str(&format!(" columns=\"{}\"", esc_attr(&serde_json::to_string(c).unwrap()))); }
            if let Some(b) = &setup.borders { s.push_str(&format!(" page-borders=\"{}\"", esc_attr(&serde_json::to_string(b).unwrap()))); }
            if !raw.is_empty() {
                s.push_str(&format!(" sect=\"{}\"", esc_attr(raw)));
            }
            if let Some(source_hf_refs) = source_hf_refs {
                s.push_str(&format!(" source-hf-refs=\"{}\"", esc_attr(&serde_json::to_string(source_hf_refs).unwrap())));
            }
            s.push('>');
            let stories = [
                ("header", Some(&setup.header)), ("footer", Some(&setup.footer)),
                ("header-even", Some(&setup.header_even)), ("footer-even", Some(&setup.footer_even)),
                ("header-first", setup.header_first.as_ref()), ("footer-first", setup.footer_first.as_ref()),
            ];
            for (tag, hf) in stories.into_iter().filter_map(|(tag, hf)| hf.map(|hf| (tag, hf))) {
                // An omitted default footer is read back as a page-number footer.
                if hf.is_empty() && hf.align.is_empty() && tag != "footer" && !tag.ends_with("-first") { continue; }
                s.push_str(&format!("<{tag} align=\"{}\"", hf.align));
                if hf.page_number {
                    s.push_str(" page-number=\"true\"");
                }
                s.push('>');
                let mut cursor = 0;
                for image in &hf.images {
                    let offset = image.offset.min(hf.text.len());
                    let offset = (cursor..=offset).rev().find(|index| hf.text.is_char_boundary(*index)).unwrap_or(cursor);
                    s.push_str(&esc(&hf.text[cursor..offset]));
                    s.push_str("<image");
                    s.push_str(&format!(" src=\"{}\"", esc_attr(&image.src)));
                    if let Some(width) = image.width { s.push_str(&format!(" width=\"{}\"", fmt_num(width))); }
                    if let Some(height) = image.height { s.push_str(&format!(" height=\"{}\"", fmt_num(height))); }
                    if let Some(crop) = image.crop { s.push_str(&format!(" crop=\"{},{},{},{}\"", fmt_num(crop[0]), fmt_num(crop[1]), fmt_num(crop[2]), fmt_num(crop[3]))); }
                    s.push_str("/>");
                    cursor = offset;
                }
                s.push_str(&esc(&hf.text[cursor..]));
                write!(s, "</{tag}>").unwrap();
            }
            s.push_str("</section>\n");
        }
        BlockKind::Chart(c) => write_chart(c, &al, s),
        BlockKind::TextBox(t) => {
            // 文本框/形状 (task-35): body is one <p> of inline text; geometry
            // rides on the tag's attrs. `shape`/`wrap` mirror docx.
            s.push_str(&format!("<text-box shape=\"{}\"", t.shape.name()));
            if let Some(w) = t.w {
                s.push_str(&format!(" width=\"{}\"", fmt_num(w)));
            }
            if let Some(h) = t.h {
                s.push_str(&format!(" height=\"{}\"", fmt_num(h)));
            }
            if let Some(c) = &t.fill {
                s.push_str(&format!(" fill=\"{}\"", esc_attr(&c.0)));
            }
            if let Some(c) = &t.stroke {
                s.push_str(&format!(" stroke=\"{}\"", esc_attr(&c.0)));
            }
            if t.stroke_w != 1. {
                s.push_str(&format!(" stroke-width=\"{}\"", fmt_num(t.stroke_w)));
            }
            if let Some(w) = t.wrap {
                s.push_str(&format!(" wrap=\"{}\"", wrap_name(w)));
            }
            if t.pos.0 != 0. { s.push_str(&format!(" pos-x=\"{}\"", fmt_num(t.pos.0))); }
            if t.pos.1 != 0. { s.push_str(&format!(" pos-y=\"{}\"", fmt_num(t.pos.1))); }
            if t.vertical { s.push_str(" text-direction=\"tb-rl\""); }
            if let Some(art) = &t.word_art {
                s.push_str(&format!(" art-fill=\"{}\"", esc_attr(&art.fill.0)));
                if let Some(c) = &art.outline {
                    s.push_str(&format!(" art-outline=\"{}\"", esc_attr(&c.0)));
                }
                s.push_str(&format!(" art-outline-width=\"{}\" art-shadow=\"{}\" art-size=\"{}\"", fmt_num(art.outline_width), art.shadow, fmt_art_size(art.font_size)));
                if let Some(c)=&art.gradient {s.push_str(&format!(" art-gradient=\"{}\"",esc_attr(&c.0)));}
                if art.warp!=WordArtWarp::None {s.push_str(&format!(" art-warp=\"{}\"",art.warp.name()));}
                if let Some(a)=art.warp_amount {s.push_str(&format!(" art-warp-amount=\"{a}\""));}
                if art.warp_shift!=0. {s.push_str(&format!(" art-warp-shift=\"{}\"",art.warp_shift));}
                if let Some(c)=&art.glow {s.push_str(&format!(" art-glow=\"{}\"",esc_attr(&c.0)));}
                if art.reflection {s.push_str(" art-reflection=\"true\"");}
                if !art.style_present {s.push_str(" art-style-present=\"false\"");}
                if let Some(xml) = &art.opaque_warp_xml { s.push_str(&format!(" art-warp-xml=\"{}\"", encode_xml_list(std::slice::from_ref(xml)))); }
                if !art.opaque_effect_xml.is_empty() { s.push_str(&format!(" art-effects-xml=\"{}\"", encode_xml_list(&art.opaque_effect_xml))); }
                if !art.opaque_empty_effect_runs.is_empty() { s.push_str(&format!(" art-empty-effect-runs=\"{}\"", encode_xml_list(&art.opaque_empty_effect_runs))); }
                if art.emit_native_empty_effects { s.push_str(" art-native-empty-effects=\"true\""); }
            }
            s.push('>');
            write_inline(&b.text, s);
            s.push_str("</text-box>\n");
        }
    }
}

/// `<chart type width height title colors><category>…</category><series name
/// values plot cat-ref val-ref/></chart>`: the shared chart model, readable. A
/// scatter series with X values of its own is `<series … own-x="true"><x>…`.
fn parse_chart(e: &Element) -> Result<crate::model::ChartBlock> {
    use pureoffice_opc::chart::{Chart, Series, SeriesPlot};
    let ty = e.attr("type").unwrap_or("column");
    let Some(&(kind, _)) = CHART_TYPES.iter().find(|(_, n)| *n == ty) else { return Err(anyhow!("unknown chart type {ty}")) };
    let text = |e: &Element| e.children.iter().map(|n| match n { Node::Text(t) => t.as_str(), _ => "" }).collect::<String>();
    let mut chart = Chart { title: e.attr("title").unwrap_or("").into(), kind, categories: vec![], series: vec![], colors: e.attr("colors").map(|c| c.split(',').map(|v| u32::from_str_radix(v.trim_start_matches('#'), 16).ok()).collect()).unwrap_or_default() };
    for n in &e.children {
        let Node::El(c) = n else { continue };
        match c.name.as_str() {
            "category" => chart.categories.push(text(c)),
            "series" => chart.series.push(Series {
                name: c.attr("name").unwrap_or("").into(),
                values: c.attr("values").unwrap_or("").split(',').filter(|_| !c.attr("values").unwrap_or("").is_empty()).map(|v| v.trim().parse::<f64>().ok().filter(|v| v.is_finite())).collect(),
                category_formula: c.attr("cat-ref").map(String::from), value_formula: c.attr("val-ref").map(String::from),
                plot: match c.attr("plot") { Some("column") => Some(SeriesPlot::Column), Some("line") => Some(SeriesPlot::Line), _ => None },
                x: c.attr("own-x").map(|_| c.children.iter().filter_map(|n| match n { Node::El(x) if x.name == "x" => Some(text(x)), _ => None }).collect()),
            }),
            _ => {}
        }
    }
    chart.validate().map_err(|e| anyhow!("invalid chart: {e}"))?;
    Ok(crate::model::ChartBlock { chart, w: e.attr("width").and_then(parse_px).unwrap_or(480.), h: e.attr("height").and_then(parse_px).unwrap_or(288.) })
}

/// `<chart type>` names of the shared chart kinds.
const CHART_TYPES: [(pureoffice_opc::chart::ChartKind, &str); 15] = {
    use pureoffice_opc::chart::ChartKind as K;
    [(K::Column, "column"), (K::StackedColumn, "stacked-column"), (K::PercentColumn, "percent-column"), (K::Bar, "bar"), (K::StackedBar, "stacked-bar"), (K::PercentBar, "percent-bar"),
     (K::Line, "line"), (K::Area, "area"), (K::StackedArea, "stacked-area"), (K::PercentArea, "percent-area"), (K::Pie, "pie"), (K::Doughnut, "doughnut"), (K::Scatter, "scatter"), (K::Radar, "radar"), (K::Combo, "combo")]
};

fn write_chart(c: &crate::model::ChartBlock, al: &str, s: &mut String) {
    use pureoffice_opc::chart::SeriesPlot;
    let kind = CHART_TYPES.iter().find(|(k, _)| *k == c.chart.kind).map_or("column", |(_, n)| n);
    let attr = |v: &str| esc_attr(v).replace('\n', "&#10;");
    write!(s, "<chart type=\"{kind}\" width=\"{}\" height=\"{}\" title=\"{}\"", fmt_num(c.w), fmt_num(c.h), attr(&c.chart.title)).unwrap();
    if !c.chart.colors.is_empty() { write!(s, " colors=\"{}\"", c.chart.colors.iter().map(|c| c.map(|c| format!("#{c:06X}")).unwrap_or_default()).collect::<Vec<_>>().join(",")).unwrap(); }
    s.push_str(al);
    s.push('>');
    for cat in &c.chart.categories { write!(s, "<category>{}</category>", esc(cat)).unwrap(); }
    for ser in &c.chart.series {
        write!(s, "<series name=\"{}\" values=\"{}\"", attr(&ser.name), ser.values.iter().map(|v| v.map(|v| v.to_string()).unwrap_or_default()).collect::<Vec<_>>().join(",")).unwrap();
        if let Some(p) = ser.plot { write!(s, " plot=\"{}\"", if p == SeriesPlot::Line { "line" } else { "column" }).unwrap(); }
        if let Some(f) = &ser.category_formula { write!(s, " cat-ref=\"{}\"", attr(f)).unwrap(); }
        if let Some(f) = &ser.value_formula { write!(s, " val-ref=\"{}\"", attr(f)).unwrap(); }
        let Some(x) = &ser.x else { s.push_str("/>"); continue };
        s.push_str(" own-x=\"true\">");
        for x in x { write!(s, "<x>{}</x>", esc(x)).unwrap(); }
        s.push_str("</series>");
    }
    s.push_str("</chart>\n");
}

/// `wrap` attr → `ImageWrap` (img + text-box share the values).
fn wrap_of(v: Option<&str>) -> Option<crate::model::ImageWrap> {
    match v {
        Some("square") => Some(crate::model::ImageWrap::Square),
        Some("tight") => Some(crate::model::ImageWrap::Tight),
        Some("top-bottom") => Some(crate::model::ImageWrap::TopBottom),
        Some("front") => Some(crate::model::ImageWrap::InFront),
        Some("behind") => Some(crate::model::ImageWrap::Behind),
        _ => None,
    }
}

/// `ImageWrap` → its `wrap` attr value.
fn wrap_name(w: crate::model::ImageWrap) -> &'static str {
    match w {
        crate::model::ImageWrap::Square => "square",
        crate::model::ImageWrap::Tight => "tight",
        crate::model::ImageWrap::TopBottom => "top-bottom",
        crate::model::ImageWrap::InFront => "front",
        crate::model::ImageWrap::Behind => "behind",
    }
}

/// `crop="l,t,r,b"`: fractions of the full image, ordered and in 0..1.
fn parse_crop(v: &str) -> Option<[f32; 4]> {
    let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    let c: [f32; 4] = n.try_into().ok()?;
    let ok = c.iter().all(|x| (0. ..=1.).contains(x)) && c[0] < c[2] && c[1] < c[3];
    (ok && c != [0., 0., 1., 1.]).then_some(c)
}

fn fmt_num(v: f32) -> String {
    if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{}", (v * 1000.0).round() / 1000.0) }
}

fn fmt_art_size(v: f32) -> String { v.to_string() }

fn write_table(t: &Table, ext: Option<&crate::model::ParaExt>, s: &mut String, depth: usize) {
    s.push_str("<table");
    if let Some(ext) = ext { s.push_str(&format!(" para-ext=\"{}\"", esc_attr(&serde_json::to_string(ext).unwrap()))); }
    if let Some(grid) = &t.column_grid {
        s.push_str(&format!(" column-grid=\"{}\" column-revisions=\"{}\"", esc_attr(&serde_json::to_string(grid).unwrap()), esc_attr(&serde_json::to_string(&t.column_revisions).unwrap())));
    }
    s.push_str(">\n");
    indent(s, depth + 1);
    s.push_str("<colgroup>");
    for (i,w) in t.col_widths.iter().enumerate() {
        s.push_str(&format!("<col width=\"{}\"", if t.has_column_revisions() { w.to_string() } else { fmt_num(*w) }));
        if let Some(align)=t.col_aligns.get(i).copied().flatten() {s.push_str(match align {Align::Left=>" align=\"left\"",Align::Center=>" align=\"center\"",Align::Right=>" align=\"right\"",Align::Justify=>" align=\"justify\""});}
        s.push_str("/>");
    }
    s.push_str("</colgroup>\n");
    let write_rows = |rows: &[Vec<TableCell>], head: bool, offset: usize, s: &mut String| {
        for (row_index, row) in rows.iter().enumerate() {
            indent(s, depth + 2);
            s.push_str("<tr");
            if let Some(revision) = t.row_revisions.get(offset + row_index).and_then(Option::as_ref) {
                let kind = match revision.kind { TrackKind::Ins => "ins", TrackKind::Del => "del" };
                s.push_str(&format!(" row-change=\"{kind}\" row-id=\"{}\" row-author=\"{}\" row-date=\"{}\"", esc_attr(&revision.id), esc_attr(&revision.author), esc_attr(&revision.date)));
            }
            s.push('>');
            for (c, cell) in row.iter().enumerate() {
                if cell.is_covered() {
                    continue;
                }
                let tag = if head || (c == 0 && t.header_col) { "th" } else { "td" };
                s.push_str(&format!("<{tag}"));
                if let Some(c) = &cell.bg {
                    s.push_str(&format!(" background-color=\"{}\"", esc_attr(&c.0)));
                }
                if let Some(c) = &cell.border {
                    s.push_str(&format!(" border-color=\"{}\"", esc_attr(&c.0)));
                }
                if let Some(v) = &cell.valign {
                    s.push_str(&format!(" vertical-align=\"{}\"", esc_attr(v)));
                }
                if cell.vertical { s.push_str(" text-direction=\"tb-rl\""); }
                if cell.colspan > 1 {
                    s.push_str(&format!(" colspan=\"{}\"", cell.colspan));
                }
                if cell.rowspan > 1 {
                    s.push_str(&format!(" rowspan=\"{}\"", cell.rowspan));
                }
                s.push('>');
                let mut inner = String::new();
                let outer = IN_CELL.replace(true);
                write_blocks(&cell.blocks, &mut inner, 0);
                IN_CELL.set(outer);
                s.push_str(&inner.replace('\n', ""));
                s.push_str(&format!("</{tag}>"));
            }
            s.push_str("</tr>\n");
        }
    };
    let h = t.header_rows.min(t.rows.len());
    if h > 0 {
        indent(s, depth + 1);
        s.push_str("<thead>\n");
        write_rows(&t.rows[..h], true, 0, s);
        indent(s, depth + 1);
        s.push_str("</thead>\n");
    }
    indent(s, depth + 1);
    s.push_str("<tbody>\n");
    write_rows(&t.rows[h..], false, h, s);
    indent(s, depth + 1);
    s.push_str("</tbody>\n");
    indent(s, depth);
    s.push_str("</table>\n");
}

/// Inline wrappers for one run, outermost first. Runs that share a prefix of
/// wrappers share the elements, so a colored paragraph is one `<span>`.
fn wrappers(m: &Marks) -> Vec<(String, &'static str)> {
    let mut w = vec![];
    // Outermost: a 批注 anchor covers whole marked-up ranges (colors, links,
    // bold …) rather than fragmenting inside them.
    if let Some(id) = &m.comment {
        w.push((format!("<comment id=\"{}\">", esc_attr(id)), "</comment>"));
    }
    if m.text_color.is_some() || m.bg_color.is_some() || m.size.is_some() || m.font.is_some() || m.color_hex.is_some() || m.vert.is_some() || m.tracked.is_some() || m.format_revision.is_some() || m.word_art_effect_xml.is_some() || m.ext.is_some() {
        let mut open = "<span".to_string();
        if let Some(c) = &m.text_color {
            open.push_str(&format!(" text-color=\"{}\"", esc_attr(&c.0)));
        }
        if let Some(c) = &m.bg_color {
            open.push_str(&format!(" background-color=\"{}\"", esc_attr(&c.0)));
        }
        if let Some(size) = m.size {
            open.push_str(&format!(" size=\"{}\"", fmt_num(size)));
        }
        if let Some(font) = &m.font {
            open.push_str(&format!(" font=\"{}\"", esc_attr(font)));
        }
        if let Some(hex) = m.color_hex {
            open.push_str(&format!(" color=\"#{hex:06X}\""));
        }
        if let Some(vert) = m.vert {
            open.push_str(match vert {
                Vert::Superscript => " vert=\"sup\"",
                Vert::Subscript => " vert=\"sub\"",
            });
        }
        if let Some(t) = &m.tracked {
            open.push_str(&format!(" track=\"{}\"", if t.kind == crate::model::TrackKind::Ins { "ins" } else { "del" }));
            if !t.id.is_empty() {
                open.push_str(&format!(" track-id=\"{}\"", esc_attr(&t.id)));
            }
            if !t.author.is_empty() {
                open.push_str(&format!(" track-author=\"{}\"", esc_attr(&t.author)));
            }
            if !t.date.is_empty() {
                open.push_str(&format!(" track-date=\"{}\"", esc_attr(&t.date)));
            }
        }
        if let Some(r) = &m.format_revision {
            open.push_str(" format-track=\"true\"");
            open.push_str(&revision_metadata_attrs("format", &r.metadata));
            let p = &r.previous;
            for (name, value) in [("bold", p.bold), ("regular", p.regular()), ("italic", p.italic), ("underline", p.underline), ("strike", p.strike), ("code", p.code)] {
                if value { open.push_str(&format!(" format-old-{name}=\"true\"")); }
            }
            if let Some(c) = &p.text_color { open.push_str(&format!(" format-old-text-color=\"{}\"", esc_attr(&c.0))); }
            if let Some(c) = &p.bg_color { open.push_str(&format!(" format-old-bg-color=\"{}\"", esc_attr(&c.0))); }
            if let Some(v) = p.size { open.push_str(&format!(" format-old-size=\"{}\"", fmt_num(v))); }
            if let Some(v) = &p.font { open.push_str(&format!(" format-old-font=\"{}\"", esc_attr(v))); }
            if let Some(v) = p.color_hex { open.push_str(&format!(" format-old-color=\"#{v:06X}\"")); }
            let ext = p.ext();
            if let Some(v) = ext.spacing { open.push_str(&format!(" format-old-spacing=\"{}\"", fmt_num(v))); }
            if ext.combine { open.push_str(" format-old-combine=\"true\""); }
            if let Some(v) = p.vert { open.push_str(match v { Vert::Superscript => " format-old-vert=\"sup\"", Vert::Subscript => " format-old-vert=\"sub\"" }); }
        }
        if let Some(effects)=&m.word_art_effect_xml {open.push_str(&format!(" wordart-effects=\"{}\"",encode_xml_list(effects)));}
        // 字符间距 / 书签 / 中文版式.
        if let Some(ext) = &m.ext { open.push_str(&format!(" ext=\"{}\"", esc_attr(&serde_json::to_string(ext).unwrap()))); }
        open.push('>');
        w.push((open, "</span>"));
    }
    if let Some(href) = &m.link {
        w.push((format!("<a href=\"{}\">", esc_attr(href)), "</a>"));
    }
    for (on, o, c) in [
        (m.bold, "<b>", "</b>"),
        (m.italic, "<em>", "</em>"),
        (m.underline, "<u>", "</u>"),
        (m.strike, "<del>", "</del>"),
        (m.code, "<code>", "</code>"),
    ] {
        if on {
            w.push((o.to_string(), c));
        }
    }
    w
}

fn write_inline(t: &RichText, s: &mut String) {
    let mut stack: Vec<(String, &'static str)> = vec![];
    let close_to = |stack: &mut Vec<(String, &'static str)>, n: usize, s: &mut String| {
        while stack.len() > n {
            s.push_str(stack.pop().unwrap().1);
        }
    };
    for (range, m) in t.spans() {
        if let Some(obj) = &m.inline {
            close_to(&mut stack, 0, s);
            // Adjacent identical objects share one run.
            for _ in t.text[range].chars() {
                s.push_str(&obj.xml);
            }
            continue;
        }
        let want = wrappers(m);
        let keep = stack.iter().zip(&want).take_while(|(a, b)| a == b).count();
        close_to(&mut stack, keep, s);
        for w in &want[keep..] {
            s.push_str(&w.0);
            stack.push(w.clone());
        }
        let mut first = true;
        for part in t.text[range].split('\n') {
            if !first {
                s.push_str("<br/>");
            }
            first = false;
            s.push_str(&esc(part));
        }
    }
    close_to(&mut stack, 0, s);
}

fn serialize_el(e: &Element) -> String {
    let mut s = format!("<{}", e.name);
    for (k, v) in &e.attrs {
        s.push_str(&format!(" {}=\"{}\"", k, esc_attr(v)));
    }
    if e.children.is_empty() {
        s.push_str("/>");
        return s;
    }
    s.push('>');
    for c in &e.children {
        match c {
            Node::Text(t) => s.push_str(&esc(t)),
            Node::El(c) => s.push_str(&serialize_el(c)),
        }
    }
    s.push_str(&format!("</{}>", e.name));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<title>示例 <b>文档</b></title>
<h1 seq="auto">一级标题</h1>
<p>普通 <b>加粗</b> <em>斜体</em> <span text-color="red" background-color="light-yellow">彩色</span> <a href="https://a.com/?x=1&amp;y=2">链接</a> <code>code</code><br/>第二行</p>
<ul>
  <li>一<ul><li>一.一</li></ul></li>
  <li>二</li>
</ul>
<ol><li seq="3">三</li><li>四</li></ol>
<checkbox done="true">完成</checkbox>
<blockquote><p>引用</p></blockquote>
<pre lang="rust" caption="例"><code>fn main() {
    println!("&lt;hi&gt;");
}</code></pre>
<hr/>
<callout emoji="💡" background-color="light-orange" border-color="orange"><p>提示</p></callout>
<grid><column width-ratio="0.5"><p>左</p></column><column width-ratio="0.5"><p>右</p></column></grid>
<table><colgroup><col width="120"/><col width="80"/></colgroup><thead><tr><th background-color="light-gray"><p>A</p></th><th><p>B</p></th></tr></thead><tbody><tr><td><p>1</p></td><td><p>2</p></td></tr></tbody></table>
<img href="https://x/y.png" width="300" caption="图"/>
<whiteboard type="blank"></whiteboard>
<p>公式 <latex>E=mc^2</latex> 与 <cite type="user" user-id="ou_1"/></p>
"#;

    #[test]
    fn icon_and_cover_round_trip() {
        let x = "<title icon=\"🐱\" cover=\"/a/b &amp; c.jpg\" cover-y=\"0.125\">T</title>\n<p>x</p>\n";
        let doc = parse(x).unwrap();
        assert_eq!(doc.icon.as_deref(), Some("🐱"));
        assert_eq!(doc.cover, Some(Cover { src: "/a/b & c.jpg".into(), x: 0., y: 0.125 }));
        assert_eq!(serialize(&doc), x);
        assert_eq!(serialize(&parse("<title>T</title>").unwrap()), "<title>T</title>\n<p></p>\n");
    }

    #[test]
    fn comments_round_trip() {
        let x = "<title>T</title>\n\
            <comments>\n\
            <comment id=\"c1\" author=\"情酱\" date=\"2025-01-31\">第一处文字</comment>\n\
            <comment id=\"c2\" resolved=\"true\">已解决的</comment>\n\
            </comments>\n\
            <p>普通 <comment id=\"c1\"><b>重点</b>字</comment> 段落</p>\n";
        let doc = parse(x).unwrap();
        assert_eq!(doc.comments.len(), 2);
        assert_eq!(doc.comments[0].author, "情酱");
        assert!(doc.comments[1].resolved);
        let (id, r) = comment_anchor(&doc.blocks, "c1").unwrap();
        assert_eq!(id, doc.blocks[0].id);
        assert_eq!(&doc.blocks[0].text.text[r], "重点字");
        assert_eq!(comment_anchor(&doc.blocks, "c2"), None);
        assert_eq!(serialize(&doc), x);
        // Anchored marks survive an unwrap when the comment is deleted.
        let mut gone = doc.clone();
        gone.comments.retain(|c| c.id != "c1");
        each_text_mut(&mut gone.blocks, &mut |t| t.update_marks(0..t.len(), |m| {
            if m.comment.as_deref() == Some("c1") {
                m.comment = None;
            }
        }));
        assert_eq!(serialize(&gone), "<title>T</title>\n<comments>\n<comment id=\"c2\" resolved=\"true\">已解决的</comment>\n</comments>\n<p>普通 <b>重点</b>字 段落</p>\n");
    }

    #[test]
    fn tracking_settings_round_trip_only_when_non_default() {
        let mut doc = Document::default();
        assert!(!serialize(&doc).contains("<tracking"));
        doc.tracking.enabled = true;
        doc.tracking.author = "Local <Writer> & 编辑者".into();
        let xml = serialize(&doc);
        let reopened = parse(&xml).unwrap();
        assert_eq!(reopened.tracking, doc.tracking);
        assert_eq!(serialize(&reopened), xml);
    }

    #[test]
    fn tracked_revision_metadata_round_trips_without_changing_default_xml() {
        let mut doc = Document::default();
        assert!(!serialize(&doc).contains("<tracking"));
        let mut text = RichText::default();
        text.push("删除", Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: "91".into(), author: "Editor A".into(), date: "2026-01-02T03:04:05Z".into() }), ..Default::default() });
        text.push("插入", Marks { tracked: Some(Tracked { kind: TrackKind::Ins, id: "92".into(), author: "Editor B".into(), date: "2026-01-02T03:04:06Z".into() }), ..Default::default() });
        doc.blocks.push(Block::new(BlockKind::Text, text));
        let xml = serialize(&doc);
        let reopened = parse(&xml).unwrap();
        assert_eq!(serialize(&reopened), xml);
        let paragraph = reopened.blocks.iter().find(|b| b.text.text == "删除插入").unwrap();
        let metadata: Vec<_> = paragraph.text.spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        assert_eq!(metadata, vec![
            Tracked { kind: TrackKind::Del, id: "91".into(), author: "Editor A".into(), date: "2026-01-02T03:04:05Z".into() },
            Tracked { kind: TrackKind::Ins, id: "92".into(), author: "Editor B".into(), date: "2026-01-02T03:04:06Z".into() },
        ]);
    }

    #[test]
    fn core_generated_revision_metadata_round_trips_through_docxml() {
        let doc = Document { blocks: vec![Block::text("前旧🙂后")], ..Default::default() };
        let mut core = crate::editor::core::Core::new(doc);
        let id = core.doc.blocks[0].id;
        let author = "本地 <评审> & \"甲\"";
        assert!(core.set_tracking(true, author));
        core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(id, 3), head: crate::editor::core::Pos::new(id, 10) };
        core.replace_in_block(id, 3..10, "新🙂");
        let expected: Vec<_> = core.text_of(id).unwrap().spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        let xml = serialize(&core.doc);
        assert!(xml.contains("本地 &lt;评审&gt; &amp; &quot;甲&quot;"));
        let reopened = parse(&xml).unwrap();
        assert_eq!(reopened.tracking, core.doc.tracking);
        let metadata: Vec<_> = reopened.blocks[0].text.spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        assert_eq!(metadata, expected);
        assert_eq!(serialize(&reopened), xml);
    }

    #[test]
    fn format_and_paragraph_mark_revisions_round_trip_through_docxml() {
        let mut block = Block::text("");
        let mut marks = Marks { bold: true, ..Default::default() };
        marks.format_revision = Some(RunFormatRevision {
            metadata: RevisionMetadata { id: "run-1".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
            previous: Box::new(Marks { italic: true, ..Default::default() }),
        });
        block.text.push("🙂", marks);
        block.align = Align::Center;
        block.paragraph_format_revision = Some(ParagraphFormatRevision {
            metadata: RevisionMetadata { id: "paragraph-1".into(), author: "Ada".into(), date: "2026-01-01T00:00:01Z".into() },
            previous: ParagraphFormat::default(),
        });
        block.paragraph_mark = Some(Tracked { kind: TrackKind::Del, id: "mark-1".into(), author: "Ada".into(), date: "2026-01-01T00:00:02Z".into() });
        let doc = Document { blocks: vec![block], ..Default::default() };
        let xml = serialize(&doc);
        let reopened = parse(&xml).unwrap();
        let paragraph = &reopened.blocks[0];
        let marks = paragraph.text.spans().next().unwrap().1;
        assert_eq!(marks.format_revision.as_ref().unwrap().metadata.id, "run-1");
        assert!(marks.format_revision.as_ref().unwrap().previous.italic);
        assert_eq!(paragraph.paragraph_format_revision.as_ref().unwrap().metadata.id, "paragraph-1");
        assert_eq!(paragraph.paragraph_mark.as_ref().unwrap().kind, TrackKind::Del);
        assert_eq!(serialize(&reopened), xml);
    }

    #[test]
    fn parse_sample() {
        let doc = parse(SAMPLE).unwrap();
        assert_eq!(doc.title.text, "示例 文档");
        let kinds: Vec<String> = doc.blocks.iter().map(|b| format!("{:?}", std::mem::discriminant(&b.kind))).collect();
        assert_eq!(doc.blocks.len(), 16, "{kinds:?}");
        let p = &doc.blocks[1];
        assert_eq!(p.text.text, "普通 加粗 斜体 彩色 链接 code\n第二行");
        assert!(matches!(doc.blocks[2].kind, BlockKind::Bullet));
        assert_eq!(doc.blocks[2].children.len(), 1);
        assert!(matches!(doc.blocks[4].kind, BlockKind::Ordered { seq: Some(3) }));
        assert!(matches!(doc.blocks[6].kind, BlockKind::Todo { done: true }));
        if let BlockKind::Code { lang, .. } = &doc.blocks[8].kind {
            assert_eq!(lang, "Rust");
        }
        assert!(doc.blocks[8].text.text.contains("println!(\"<hi>\");"));
        if let BlockKind::Table(t) = &doc.blocks[12].kind {
            assert_eq!(t.header_rows, 1);
            assert_eq!(t.col_widths, vec![120.0, 80.0]);
        } else {
            panic!("table expected");
        }
    }

    #[test]
    fn nested_text_children_and_folds_round_trip() {
        let src = "<title>T</title><p folded=\"true\">p<p>child</p></p><h2>h<ul><li>x</li></ul></h2><ul><li folded=\"true\">a<ul><li>b</li></ul></li></ul><checkbox done=\"false\" folded=\"true\">t<p>c</p></checkbox>";
        let doc = parse(src).unwrap();
        assert_eq!(doc.blocks.len(), 4);
        assert!(doc.blocks.iter().all(|b| !b.children.is_empty()));
        assert_eq!(doc.blocks.iter().map(|b| b.folded).collect::<Vec<_>>(), vec![true, false, true, true]);
        let xml = serialize(&doc);
        assert!(xml.contains("<p folded=\"true\">p\n  <p>child</p>\n</p>") || xml.contains("<p folded=\"true\">p<p>child</p></p>"), "{xml}");
        assert_eq!(serialize(&parse(&xml).unwrap()), xml);
    }

    #[test]
    fn block_background_round_trips() {
        let src = "<title>T</title><p background-color=\"light-blue\">p</p><ul><li background-color=\"light-red\">a</li></ul><blockquote background-color=\"light-gray\"><p>q</p></blockquote><hr background-color=\"light-red\"/>";
        let doc = parse(src).unwrap();
        let bgs: Vec<_> = doc.blocks.iter().map(|b| b.bg.as_ref().map(|c| c.0.clone())).collect();
        assert_eq!(bgs, vec![Some("light-blue".into()), Some("light-red".into()), Some("light-gray".into()), None]);
        let xml = serialize(&doc);
        assert!(xml.contains("<p background-color=\"light-blue\">p</p>"), "{xml}");
        assert!(xml.contains("<blockquote background-color=\"light-gray\">"), "{xml}");
        assert_eq!(serialize(&parse(&xml).unwrap()), xml);
    }

    /// `FDL_PERF_DOC=<file.xml> cargo test --release -- --ignored parse_and_serialize_speed --nocapture`
    #[test]
    #[ignore]
    fn parse_and_serialize_speed() {
        let path = std::env::var("FDL_PERF_DOC").expect("FDL_PERF_DOC");
        let xml = std::fs::read_to_string(path).unwrap();
        let t = std::time::Instant::now();
        let doc = parse(&xml).unwrap();
        let parsed = t.elapsed();
        let t = std::time::Instant::now();
        let out = serialize(&doc);
        let serialized = t.elapsed();
        let t = std::time::Instant::now();
        let copy = doc.clone();
        let cloned = t.elapsed();
        eprintln!("{} bytes: parse {parsed:?}, serialize {serialized:?}, clone {cloned:?}", out.len());
        drop(copy);
    }

    #[test]
    fn cell_content_keeps_its_newlines() {
        let src = "<title>T</title><table><colgroup><col width=\"100\"/></colgroup><tbody><tr><td><pre lang=\"rust\"><code>fn a() {\n    1\n}</code></pre><p>x<br/>y</p><chat_card id=\"c\">a\nb</chat_card></td></tr></tbody></table><pre lang=\"rust\"><code>top\nlevel</code></pre>";
        let doc = parse(src).unwrap();
        let xml = serialize(&doc);
        let doc2 = parse(&xml).unwrap();
        let BlockKind::Table(t) = &doc2.blocks[0].kind else { panic!("{xml}") };
        let cell = &t.rows[0][0].blocks;
        assert_eq!(cell[0].text.text, "fn a() {\n    1\n}", "{xml}");
        assert_eq!(cell[1].text.text, "x\ny", "{xml}");
        assert!(matches!(&cell[2].kind, BlockKind::Raw { xml, .. } if xml.contains("a\nb")), "{xml}");
        // Outside tables code keeps literal newlines.
        assert!(xml.contains("<code>top\nlevel</code>"), "{xml}");
        assert_eq!(serialize(&doc2), xml);
    }

    #[test]
    fn round_trip_is_stable() {
        let doc = parse(SAMPLE).unwrap();
        let xml = serialize(&doc);
        let doc2 = parse(&xml).unwrap();
        let xml2 = serialize(&doc2);
        assert_eq!(xml, xml2);
        assert_eq!(doc.plain_text(), doc2.plain_text());
        assert!(xml.contains("<latex>E=mc^2</latex>"));
        assert!(xml.contains("<cite type=\"user\" user-id=\"ou_1\"/>"));
        assert!(xml.contains("<whiteboard type=\"blank\"/>"));
        assert!(xml.contains("<span text-color=\"red\" background-color=\"light-yellow\">彩色</span>"));
    }

    /// The object `o` written out and read back.
    fn reread(o: &Inline) -> InlineKind {
        let doc = parse(&format!("<title>T</title><p>{}</p>", o.xml)).unwrap();
        doc.blocks[0].text.runs[0].marks.inline.clone().unwrap().kind
    }

    #[test]
    fn equations_are_single_objects() {
        let doc = parse("<title>T</title><p>a<latex>x&lt;1</latex><latex>x&lt;1</latex>b</p>").unwrap();
        let t = &doc.blocks[0].text;
        assert_eq!(t.text, "a\u{fffc}\u{fffc}b");
        let (_, m) = t.spans().nth(1).unwrap();
        assert_eq!(m.inline.as_ref().unwrap().equation(), Some("x<1"));
        assert!(serialize(&doc).contains("a<latex>x&lt;1</latex><latex>x&lt;1</latex>b"));
        assert_eq!(reread(&to_inline(InlineKind::Equation("a&b<c>".into()))), InlineKind::Equation("a&b<c>".into()));
        assert_eq!(doc.plain_text(), "ax<1x<1b");
    }

    #[test]
    fn buttons_are_inline_objects() {
        let doc = parse("<title>T</title><p>a<button action=\"OpenLink\" src=\"https://x.cn/?a=1&amp;b\" background-color=\"deep-red\">去 &lt;看&gt;</button>b</p><button action=\"DuplicatePage\">复制</button>").unwrap();
        assert_eq!(doc.blocks.len(), 2);
        let t = &doc.blocks[0].text;
        assert_eq!(t.text, "a\u{fffc}b");
        let (_, m) = t.spans().nth(1).unwrap();
        let b = m.inline.as_ref().unwrap().button().unwrap().clone();
        assert_eq!((b.text.as_str(), b.action, b.src.as_str(), b.color.as_str()), ("去 <看>", ButtonAction::OpenLink, "https://x.cn/?a=1&b", "deep-red"));
        assert_eq!(reread(&to_inline(InlineKind::Button(b.clone()))), InlineKind::Button(b));
        let (_, m) = doc.blocks[1].text.spans().next().unwrap();
        assert_eq!(m.inline.as_ref().unwrap().button().unwrap().action, ButtonAction::DuplicatePage);
        let xml = serialize(&doc);
        assert_eq!(serialize(&parse(&xml).unwrap()), xml);
    }

    #[test]
    fn doc_links_round_trip() {
        let doc = parse("<title>T</title><p>见 <cite type=\"doc\" doc-id=\"abc\" file-type=\"docx\">A &amp; B</cite></p>").unwrap();
        let (_, m) = doc.blocks[0].text.spans().find(|(_, m)| m.inline.is_some()).unwrap();
        let l = m.inline.as_ref().unwrap().doc_link().unwrap().clone();
        assert_eq!(l, InlineDocLink { id: "abc".into(), title: "A & B".into() });
        assert_eq!(reread(&to_inline(InlineKind::DocLink(l.clone()))), InlineKind::DocLink(l));
        assert!(serialize(&doc).contains("<cite type=\"doc\" doc-id=\"abc\" file-type=\"docx\">A &amp; B</cite>"));
    }

    #[test]
    fn reminders_round_trip() {
        let doc = parse("<title>T</title><p>交付 <time expire-time=\"1761200000000\" notify-time=\"1761199700000\" should-notify=\"false\">x</time> 前</p>").unwrap();
        let (_, m) = doc.blocks[0].text.spans().find(|(_, m)| m.inline.is_some()).unwrap();
        let r = *m.inline.as_ref().unwrap().reminder().unwrap();
        assert_eq!((r.expire, r.notify, r.should_notify), (1761200000000, 1761199700000, false));
        assert_eq!(reread(&to_inline(InlineKind::Reminder(r))), InlineKind::Reminder(r));
        let w = to_inline(InlineKind::Reminder(InlineReminder { whole_day: true, should_notify: true, ..r }));
        assert!(w.xml.contains("is-whole-day=\"true\""));
        assert_eq!(reread(&w), w.kind);
        let xml = serialize(&doc);
        assert_eq!(serialize(&parse(&xml).unwrap()), xml);
    }

    #[test]
    fn adjacent_runs_share_wrappers() {
        let xml = "<title>T</title><p><span text-color=\"red\">a <b>b</b> <a href=\"https://x\">c</a></span><b>d<em>e</em></b></p>";
        let out = serialize(&parse(xml).unwrap());
        assert!(out.contains("<p><span text-color=\"red\">a <b>b</b> <a href=\"https://x\">c</a></span><b>d<em>e</em></b></p>"), "{out}");
    }

    #[test]
    fn table_spans_and_header_column() {
        let x = "<title>T</title>\n<table>\n  <colgroup><col width=\"120\"/><col width=\"100\"/><col width=\"100\"/></colgroup>\n  <thead>\n    <tr><th colspan=\"2\"><p>a</p></th><th><p>c</p></th></tr>\n  </thead>\n  <tbody>\n    <tr><th rowspan=\"2\"><p>d</p></th><td><p>e</p></td><td><p>f</p></td></tr>\n    <tr><td><p>h</p></td><td><p>i</p></td></tr>\n  </tbody>\n</table>\n";
        let doc = parse(x).unwrap();
        let BlockKind::Table(t) = &doc.blocks[0].kind else { panic!() };
        assert_eq!((t.header_rows, t.header_col, t.ncols()), (1, true, 3));
        assert!(t.rows[0][1].is_covered() && t.rows[2][0].is_covered());
        assert_eq!(t.rows[2][1].blocks[0].text.text, "h");
        let out = serialize(&doc);
        assert!(out.contains("<tr><th rowspan=\"2\"><p>d</p></th><td><p>e</p></td><td><p>f</p></td></tr>"), "{out}");
        assert!(out.contains("<tr><th colspan=\"2\"><p>a</p></th><th><p>c</p></th></tr>"), "{out}");
        let again = parse(&out).unwrap();
        let BlockKind::Table(t2) = &again.blocks[0].kind else { panic!() };
        assert_eq!((t2.header_rows, t2.header_col, t2.rows.len()), (1, true, 3));
    }

    #[test]
    fn files_round_trip() {
        let x = "<title>T</title>\n<figure view-type=\"Preview\" align=\"center\"><source path=\"/a/报告 &amp; 1.docx\" name=\"报告 &amp; 1.docx\"/></figure>\n<figure view-type=\"Card\"><source token=\"boxcnX\" name=\"b.zip\"/></figure>\n<p>见 <source path=\"/a/c.pdf\" name=\"c.pdf\"/> 附件</p>\n";
        let doc = parse(x).unwrap();
        let BlockKind::File(f) = &doc.blocks[0].kind else { panic!("file expected") };
        assert_eq!((f.src.as_str(), f.name.as_str(), f.view), ("/a/报告 & 1.docx", "报告 & 1.docx", FileView::Preview));
        assert_eq!(doc.blocks[0].align, Align::Center);
        let BlockKind::File(f) = &doc.blocks[1].kind else { panic!("file expected") };
        assert_eq!((f.src_kind.as_str(), f.view), ("token", FileView::Card));
        let (_, m) = doc.blocks[2].text.spans().find(|(_, m)| m.inline.is_some()).unwrap();
        assert_eq!(m.inline.as_ref().unwrap().file().unwrap().name, "c.pdf");
        assert_eq!(serialize(&doc), x);
        // A bare `<source>` block is a card named after its path.
        let doc = parse("<title>T</title><source path=\"/x/y.mp4\"/>").unwrap();
        let BlockKind::File(f) = &doc.blocks[0].kind else { panic!("file expected") };
        assert_eq!((f.name.as_str(), f.view), ("y.mp4", FileView::Card));
    }

    #[test]
    fn tracked_section_revision_docxml_rejects_orphan_incomplete_and_unmodeled_history() {
        let setup = crate::page::PageSetup::default();
        let mut section = Block::new(BlockKind::Section { setup: Box::new(setup.clone()), raw: String::new(), source_hf_refs: None }, RichText::default());
        section.section_revision = Some(SectionRevision { metadata: RevisionMetadata { id: "".into(), author: "Ada".into(), date: "2026-03-04T05:06:07Z".into() }, previous: Box::new(setup), raw: String::new() });
        let xml = serialize(&Document { blocks: vec![section], ..Default::default() });
        assert!(parse(&xml).is_ok());
        for bad in [xml.replace("section-author=", "unknown-author="), xml.replace("<section ", "<p ").replace("</section>", "</p>"), xml.replace("section-raw=\"\"", "section-raw=\"bad raw\""), xml.replace("section-raw=\"\"", "section-raw=\"\" section-raw=\"\""), format!("<blockquote>{xml}</blockquote>")] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    /// Every block kind, in the canonical saved form: loading and saving it changes nothing.
    #[test]
    fn pr18_round3_0004_lists_keep_absolute_spacing() {
        for kind in [BlockKind::Bullet, BlockKind::Ordered { seq: Some(2) }] {
            let mut block = Block::new(kind, RichText::plain("item")); block.para.absolute_line_spacing = Some(AbsoluteLineSpacing::Exact(480));
            let mut doc = Document { blocks: vec![block], ..Default::default() };
            for _ in 0..2 { doc = parse(&serialize(&doc)).unwrap(); assert_eq!(doc.blocks[0].para.absolute_line_spacing, Some(AbsoluteLineSpacing::Exact(480))); }
        }
    }

    #[test]
    fn fixture_round_trips() {
        let x = include_str!("../tests/fixtures/all-blocks.xml");
        let doc = parse(x).unwrap();
        assert_eq!(serialize(&doc), x);
        let text = doc.plain_text();
        for s in ["被折叠的段落", "尾随空格 \n", "\n \n", "fn main() {\n    println!(\"<hi> & 'q'\");\n\n}", "a = 1\nb = 2", "\\frac{1}{2}", "空项下的段落"] {
            assert!(text.contains(s), "{s:?} missing from {text:?}");
        }
    }

    #[test]
    fn section_custom_paper_docxml_round_trips_exact_values() {
        let mut setup = crate::page::PageSetup::default();
        setup.custom_paper_mm = Some((210.12345, 297.543_2));
        setup.portrait = false;
        setup.section_start = SectionBreak::Continuous;
        let doc = Document {
            blocks: vec![Block::new(BlockKind::Section { setup: Box::new(setup.clone()), raw: String::new(), source_hf_refs: None }, RichText::default())],
            ..Default::default()
        };
        let xml = serialize(&doc);
        assert!(xml.contains("paper-width-mm=\"") && xml.contains("paper-height-mm=\""), "{xml}");
        let round_trip = parse(&xml).unwrap();
        let BlockKind::Section { setup: round_trip_setup, .. } = &round_trip.blocks[0].kind else { panic!("section setup missing") };
        assert_eq!(round_trip_setup.custom_paper_mm, setup.custom_paper_mm);
        assert!(xml.contains("section-start=\"continuous\""));
        let BlockKind::Section { setup, .. } = &round_trip.blocks[0].kind else { panic!("section missing") };
        assert_eq!(setup.section_start, SectionBreak::Continuous);
        assert_eq!(round_trip_setup.portrait, setup.portrait);
        assert_eq!((round_trip_setup.sect_pr().pg_w, round_trip_setup.sect_pr().pg_h), (setup.sect_pr().pg_w, setup.sect_pr().pg_h));
        for attr in ["paper-width-mm=\"0\"", "paper-height-mm=\"NaN\"", "paper-width-mm=\"40000000\""] {
            let xml = format!("<title></title>\n<section {attr} paper-height-mm=\"200\"></section>\n");
            assert!(parse(&xml).is_err(), "{xml}");
        }
        assert!(parse("<title></title>\n<section paper-width-mm=\"200\"></section>\n").is_err());
    }

    #[test]
    fn section_source_header_footer_refs_round_trip_and_validate() {
        let refs = [Some("header\"&".into()), None, Some("even".into()), None, Some("first".into()), None];
        let document = Document { blocks: vec![Block::new(BlockKind::Section {
            setup: Box::new(crate::page::PageSetup::default()), raw: String::new(), source_hf_refs: Some(Box::new(refs.clone())),
        }, RichText::default())], ..Default::default() };
        let xml = serialize(&document);
        let parsed = parse(&xml).unwrap();
        let BlockKind::Section { source_hf_refs, .. } = &parsed.blocks[0].kind else { panic!("section missing") };
        assert_eq!(source_hf_refs.as_deref(), Some(&refs));
        assert_eq!(serialize(&parsed), xml);
        for value in ["[]", "invalid", "[null,null,null,null,null,42]"] {
            assert!(parse(&format!(r#"<document><section source-hf-refs="{value}"/></document>"#)).is_err());
        }
    }

    #[test]
    fn section_footerless_docxml_round_trip_with_and_without_revision() {
        use crate::page::{HeaderFooter, PageSetup};
        let current = PageSetup { footer: HeaderFooter::default(), ..Default::default() };
        let mut section = Block::new(BlockKind::Section { setup: Box::new(current.clone()), raw: String::new(), source_hf_refs: None }, RichText::default());
        for pending in [false, true] {
            if pending {
                section.section_revision = Some(SectionRevision {
                    metadata: RevisionMetadata { id: "91".into(), author: "Ada".into(), date: String::new() },
                    previous: Box::new(PageSetup { portrait: false, ..current.clone() }), raw: String::new(),
                });
            }
            let doc = Document { blocks: vec![section.clone()], ..Default::default() };
            let reopened = parse(&serialize(&doc)).unwrap();
            let BlockKind::Section { setup, .. } = &reopened.blocks[0].kind else { panic!() };
            assert_eq!(setup.footer, current.footer);
            assert_eq!(reopened.blocks[0].section_revision, section.section_revision);
        }
    }

    #[test]
    fn word_art_docxml_round_trip() {
        let x = include_str!("../tests/fixtures/all-blocks.xml");
        let doc = parse(x).unwrap();
        assert_eq!(serialize(&doc), x);
        let art = doc.blocks.iter().find_map(|b| match &b.kind { BlockKind::TextBox(t) => t.word_art.as_ref(), _ => None }).unwrap();
        assert_eq!(art.fill.0, "red");
        assert_eq!(art.outline.as_ref().unwrap().0, "blue");
        assert_eq!((art.outline_width, art.shadow, art.font_size), (2., true, 48.));
        let plain = parse("<text-box shape=\"rect\" width=\"200\" height=\"80\" art-fill=\"green\" art-outline-width=\"1\" art-shadow=\"false\" art-size=\"36\">A</text-box>\n").unwrap();
        assert_eq!(serialize(&plain), "<title></title>\n<text-box shape=\"rect\" width=\"200\" height=\"80\" art-fill=\"green\" art-outline-width=\"1\" art-shadow=\"false\" art-size=\"36\">A</text-box>\n");
        let BlockKind::TextBox(t) = &plain.blocks[0].kind else { panic!("text box expected") };
        assert_eq!(t.word_art.as_ref().unwrap().outline, None);
    }

    #[test]
    fn word_art_attributes_reject_unrepresented_and_invalid_values() {
        for xml in [
            "<text-box art-fill=\"red\" art-future-effect=\"blur\"/>",
            "<text-box art-outline=\"blue\"/>",
            "<text-box art-fill=\"red\" art-warp=\"textUnknown\"/>",
            "<text-box art-fill=\"red\" art-outline-width=\"NaN\"/>",
            "<text-box art-fill=\"red\" art-size=\"NaN\"/>",
            "<text-box art-fill=\"red\" art-size=\"Inf\"/>",
            "<text-box art-fill=\"red\" art-warp=\"textWave1\" art-warp-amount=\"NaN\"/>",
            "<text-box art-fill=\"red\" art-warp=\"textWave1\" art-warp-shift=\"-Inf\"/>",
            "<text-box art-fill=\"red\" art-shadow=\"maybe\"/>",
        ] {
            assert!(parse(xml).is_err(), "accepted {xml}");
        }
        for size in ["1.3333332", "1.3331", "2184.1"] {
            let xml = format!("<text-box art-fill=\"red\" art-size=\"{size}\"/>");
            assert!(parse(&xml).is_err(), "accepted {xml}");
        }
        for size in [2. / 1.5, 3276. / 1.5] {
            let xml = format!("<text-box art-fill=\"red\" art-size=\"{size}\"/>");
            assert!(parse(&xml).is_ok(), "rejected {xml}");
        }
        let legacy = parse("<text-box art-fill=\"red\" art-size=\"1.333\"/>").unwrap();
        let legacy_xml = serialize(&legacy);
        assert!(legacy_xml.contains("art-size=\"1.333\""), "{legacy_xml}");
        assert_eq!(serialize(&parse(&legacy_xml).unwrap()), legacy_xml);
        let canonical = "<title></title>\n<text-box art-fill=\"red\" art-warp=\"textWave1\" art-warp-amount=\"0.15\" art-warp-shift=\"0.05\">A</text-box>\n";
        let doc = parse(canonical).unwrap();
        assert_eq!(serialize(&parse(&serialize(&doc)).unwrap()), serialize(&doc));
    }

    #[test]
    fn wordart_attributes_are_checked_only_on_modeled_text_boxes() {
        let raw = parse("<future><text-box art-new=\"keep\"/></future>").unwrap();
        assert!(matches!(&raw.blocks[0].kind, BlockKind::Raw { xml, .. } if xml.contains("<text-box art-new=\"keep\"/>")));
        let raw_xml = serialize(&raw);
        assert_eq!(serialize(&parse(&raw_xml).unwrap()), raw_xml);
        assert!(raw_xml.contains("<future><text-box art-new=\"keep\"/></future>"));

        let inline = parse("<p>before<future><text-box art-new=\"keep\"/></future>end</p>").unwrap();
        let inline_xml = serialize(&inline);
        assert_eq!(serialize(&parse(&inline_xml).unwrap()), inline_xml);
        assert!(inline_xml.contains("<text-box art-new=\"keep\"/>"));

        for xml in [
            "<blockquote><text-box art-fill=\"red\" art-new=\"reject\"/></blockquote>",
            "<table><tbody><tr><td><text-box art-fill=\"red\" art-new=\"reject\"/></td></tr></tbody></table>",
        ] {
            assert!(parse(xml).is_err(), "accepted modeled nested WordArt: {xml}");
        }
    }

    /// Older versions indented the blocks inside a cell; that layout is not content.
    #[test]
    fn indented_cells_from_older_versions() {
        let doc = parse("<table><tbody><tr><td><ul>  <li>a    <p>b</p>  </li></ul><p>c  <p>d</p></p></td></tr></tbody></table>").unwrap();
        let x = serialize(&doc);
        assert!(x.contains("<td><ul><li>a<p>b</p></li></ul><p>c<p>d</p></p></td>"), "{x}");
    }

    /// Round-trips every document of a real library: FDL_ROUNDTRIP_DIR=<library>/docs cargo test -- --ignored
    #[test]
    #[ignore]
    fn library_round_trips() {
        let dir = std::env::var("FDL_ROUNDTRIP_DIR").expect("FDL_ROUNDTRIP_DIR");
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.extension().is_none_or(|x| x != "xml") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            let doc = parse(&src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let x = serialize(&doc);
            let again = parse(&x).unwrap();
            assert_eq!(serialize(&again), x, "{} is not stable", path.display());
            assert_eq!(again.plain_text(), doc.plain_text(), "{} lost text", path.display());
        }
    }
    #[test]
    fn m3_rich_text_and_paragraph_attributes_round_trip() {
        let xml = "<title>T</title>\n<p align=\"center\" indent-first=\"28\" indent-left=\"14\" line-spacing=\"1.5\" space-before=\"6\" space-after=\"6\">\n  A<span size=\"16\" font=\"黑体\" color=\"#FF0000\" vert=\"sup\">B</span><span vert=\"sub\">C</span>\n</p>\n";
        let doc = parse(xml).expect("parse");
        let p = &doc.blocks[0];
        assert_eq!(p.para.indent_first, 28.);
        assert_eq!(p.para.indent_left, 14.);
        assert_eq!(p.para.line_spacing, 1.5);
        assert_eq!(p.para.space_before, 6.);
        assert_eq!(p.align, Align::Center);
        let spans: Vec<_> = p.text.spans().collect();
        assert_eq!(spans[0].1.font, None);
        let sup = spans.iter().find(|(_, m)| m.vert == Some(Vert::Superscript)).expect("sup span");
        assert_eq!(sup.1.size, Some(16.));
        assert_eq!(sup.1.font.as_deref(), Some("黑体"));
        assert_eq!(sup.1.color_hex, Some(0xFF0000));
        let sub = spans.iter().find(|(_, m)| m.vert == Some(Vert::Subscript)).expect("sub span");
        assert_eq!(sub.1.size, None);
        // Our writer keeps the attributes and is stable from the second pass on.
        let once = serialize(&doc);
        for attr in ["indent-first=\"28\"", "indent-left=\"14\"", "line-spacing=\"1.5\"", "space-before=\"6\"", "size=\"16\"", "font=\"黑体\"", "color=\"#FF0000\"", "vert=\"sup\"", "vert=\"sub\""] {
            assert!(once.contains(attr), "missing {attr} in {once}");
        }
        assert_eq!(serialize(&parse(&once).expect("reparse")), once);
        // The default paragraph shape writes no attributes at all.
        let plain = parse("<title>T</title>\n<p>x</p>\n").unwrap();
        assert!(plain.blocks[0].para.is_default());
        assert_eq!(serialize(&plain), "<title>T</title>\n<p>x</p>\n");
    }

    #[test]
    fn opaque_wordart_xml_rejects_malformed_dtd_and_namespace_spoofing() {
        use base64::Engine as _;
        let encode=|fragment:&str|base64::engine::general_purpose::STANDARD.encode(fragment.as_bytes());
        let document=|fragment:&str|format!("<text-box art-fill=\"blue\" art-warp-xml=\"{}\">x</text-box>",encode(fragment));
        let valid="<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" prst=\"textNoShape\"/>";
        parse(&document(valid)).unwrap_or_else(|error|panic!("valid fragment rejected: {error:#}"));
        for fragment in [
            "<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" prst=\"textNoShape\">",
            "<a:prstTxWarp/>",
            "<a:prstTxWarp xmlns:a=\"urn:spoof\"/>",
            "<x:prstTxWarp xmlns:x=\"http://schemas.openxmlformats.org/drawingml/2006/main\"/>",
            "<w14:scene3d xmlns:w14=\"http://schemas.microsoft.com/office/word/2010/wordml\"/>",
            "<!DOCTYPE a:prstTxWarp [<!ENTITY x \"payload\">]><a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"/>",
            "<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" a:val=\"&bogus;\"/>",
            "<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:ext uri=\"x\">&bogus;</a:ext></a:prstTxWarp>",
            "<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:x=\"urn:x\" xmlns:y=\"urn:x\" x:v=\"1\" y:v=\"2\"/>",
        ] {assert!(parse(&document(fragment)).is_err(),"accepted {fragment}");}
        let raw=parse("<unknown art-warp-xml=\"not-base64\"><span wordart-effects=\"also-not-base64\">x</span></unknown>").expect("Raw XML attributes are not modeled WordArt");
        assert!(matches!(&raw.blocks[0].kind,BlockKind::Raw{xml,..} if xml.contains("not-base64")));
        assert!(parse("<text-box><span wordart-effects=\"not-base64\">x</span></text-box>").is_err());
        let effect=base64::engine::general_purpose::STANDARD.encode(b"<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"/>");
        assert!(parse(&format!("<text-box><span wordart-effects=\"{effect}\">x</span></text-box>")).is_err());
    }

    #[test]
    fn opaque_wordart_spans_validate_only_in_modeled_inline_contexts() {
        use base64::Engine as _;
        let raw="<w14:scene3d xmlns:w14=\"http://schemas.microsoft.com/office/word/2010/wordml\"/>";
        let effect=base64::engine::general_purpose::STANDARD.encode(raw.as_bytes());
        let expected=vec![raw.to_string()];
        let footnote=parse(&format!("<p><footnote><span wordart-effects=\"{effect}\">note</span></footnote></p>")).unwrap();
        let note=footnote.blocks[0].text.runs.iter().find_map(|run|match run.marks.inline.as_ref().map(|inline|&inline.kind){Some(InlineKind::Note(note))=>Some(note),_=>None}).unwrap();
        assert_eq!(note.body.text,"note");
        assert!(note.body.runs.iter().all(|run|run.marks.word_art_effect_xml.as_ref()==Some(&expected)));

        let nested=parse(&format!("<p><span wordart-effects=\"{effect}\">outer<span>inner</span></span></p>")).unwrap();
        assert!(nested.blocks[0].text.runs.iter().all(|run|run.marks.word_art_effect_xml.as_ref()==Some(&expected)));
        assert!(parse("<callout><p><span wordart-effects=\"bad\">x</span></p></callout>").is_err());

        let raw_inline=parse("<p><unknown><span wordart-effects=\"bad\">x</span></unknown></p>").expect("unknown inline XML stays raw");
        let once=serialize(&raw_inline);
        assert!(once.contains("<unknown><span wordart-effects=\"bad\">x</span></unknown>"));
        assert_eq!(serialize(&parse(&once).unwrap()),once);
    }

}
