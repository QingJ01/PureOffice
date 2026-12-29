use comrak::{Arena, Options, nodes::{AstNode, NodeValue}};
use std::path::{Path,PathBuf};
use url::Url;
use uuid::Uuid;

const CSP: &str = "default-src 'none'; script-src 'none'; connect-src 'none'; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'; img-src file: data:; style-src 'unsafe-inline'";
const BLOCKED_IMAGE: &str = "data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=";
const TABLE_CSS: &str = "table{border-collapse:collapse;display:block;width:max-content;min-width:100%;max-width:100%;overflow-x:auto}\nth,td{border:1px solid color-mix(in srgb,CanvasText 28%,transparent);padding:.45em .75em;min-width:6em;overflow-wrap:normal;word-break:normal;text-align:left}\nth[align=\"center\"],td[align=\"center\"]{text-align:center}\nth[align=\"right\"],td[align=\"right\"]{text-align:right}";

pub fn export_html(source: &str, title: &str, source_path: Option<&Path>) -> String {
    export_html_with_files(source,title,source_path,&[])
}

/// As [`export_html`], for a text whose [`super::Export::files`] are not in place yet: links to them
/// go to the files they are copies of.
pub fn export_html_with_files(source:&str,title:&str,source_path:Option<&Path>,files:&[(PathBuf,String)])->String {
    export_html_with_marker(source,title,source_path,None,files)
}

pub(super) fn export_html_with_break_marker(source:&str,title:&str,source_path:Option<&Path>,break_marker:&str)->String {
    export_html_with_marker(source,title,source_path,Some(break_marker),&[])
}

fn export_html_with_marker(source:&str,title:&str,source_path:Option<&Path>,break_marker:Option<&str>,files:&[(PathBuf,String)])->String {
    let mut options = Options::default();
    options.extension.table = true;
    options.extension.strikethrough = true;
    options.extension.tasklist = true;
    options.extension.autolink = true;
    options.extension.footnotes = true;
    options.extension.header_ids = Some(String::new());
    options.extension.tagfilter = true;
    options.render.unsafe_ = false;

    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let arena = Arena::new();
    let root = comrak::parse_document(&arena, source, &options);
    if !files.is_empty() {
        for node in root.descendants() {
            if let NodeValue::Image(link)|NodeValue::Link(link)=&mut node.data.borrow_mut().value
                && let Some((file,_))=files.iter().find(|(_,rel)|super::same_link(&link.url,rel))
                && let Ok(url)=Url::from_file_path(file) {link.url=url.to_string();}
        }
    }
    let base_url = source_path.and_then(file_base);
    let mut local_urls=Vec::new();
    sanitize(root, &arena, base_url.as_ref(), source, break_marker, &mut local_urls);
    let mut rendered = Vec::new();
    let _ = comrak::format_html(root, &options, &mut rendered);
    let mut body = String::from_utf8_lossy(&rendered).into_owned();
    for (marker,url) in local_urls {
        for attribute in ["href", "src"] {
            body=body.replace(&format!("{attribute}=\"{marker}\""),&format!("{attribute}=\"{}\"",escape_html(&url)));
        }
    }
    format!("<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\n<title>{}</title>\n<style>\n:root{{color-scheme:light dark;color:CanvasText;background:Canvas;font-family:system-ui,-apple-system,\"Segoe UI\",\"Noto Sans CJK SC\",\"Noto Sans CJK JP\",sans-serif;line-height:1.7}}\nbody{{margin:0 auto;padding:clamp(20px,5vw,56px);max-width:900px;overflow-wrap:anywhere}}\nmain{{min-width:0}}\nh1,h2,h3,h4,h5,h6{{line-height:1.25;margin:1.6em 0 .65em}}\nh1{{font-size:2.1em;border-bottom:1px solid color-mix(in srgb,CanvasText 24%,transparent);padding-bottom:.3em}}\np,ul,ol,blockquote,table,pre{{margin:1em 0}}\nblockquote{{border-left:3px solid color-mix(in srgb,CanvasText 38%,transparent);margin-left:0;padding:.1em 1em;color:inherit;opacity:.85}}\ncode,pre{{font-family:ui-monospace,SFMono-Regular,Consolas,\"Liberation Mono\",monospace}}\ncode{{background:color-mix(in srgb,CanvasText 10%,Canvas);border-radius:4px;padding:.12em .35em}}\npre{{overflow:auto;padding:1em;border-radius:8px;background:color-mix(in srgb,CanvasText 10%,Canvas)}}\npre code{{background:none;padding:0}}\n{TABLE_CSS}\nimg{{max-width:100%;height:auto}}\nhr{{border:0;border-top:1px solid color-mix(in srgb,CanvasText 28%,transparent);margin:2em 0}}\na{{color:inherit;text-underline-offset:.16em}}\n</style>\n</head>\n<body><main>\n{body}\n</main></body>\n</html>\n", escape_html(title), body = body)
}

fn file_base(path: &Path) -> Option<Url> {
    let path = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().ok()?.join(path) };
    let mut url = Url::from_file_path(path).ok()?;
    url.path_segments_mut().ok()?.pop().push("");
    Some(url)
}

fn sanitize<'a>(root: &'a AstNode<'a>, arena:&'a Arena<AstNode<'a>>, base: Option<&Url>, source:&str, break_marker:Option<&str>, local_urls:&mut Vec<(String,String)>) {
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        nodes.extend(node.children());
        let generated_block_breaks=if let Some(marker)=break_marker {
            let data=node.data.borrow();
            match &data.value {NodeValue::HtmlBlock(block)=>generated_break_count(&block.literal,marker),_=>None}
        } else {None};
        if let Some(count)=generated_block_breaks {
            node.data.borrow_mut().value=NodeValue::Paragraph;
            for _ in 0..count {node.append(arena.alloc(NodeValue::LineBreak.into()));}
            continue;
        }
        let replacement = {
            let data = node.data.borrow();
            match &data.value {
                NodeValue::HtmlBlock(block) => Some(NodeValue::Text(block.literal.clone())),
                NodeValue::HtmlInline(html) if break_marker==Some(html.as_str()) => Some(NodeValue::LineBreak),
                NodeValue::HtmlInline(html) => Some(NodeValue::Text(html.clone())),
                NodeValue::Image(link) if safe_data_image(&link.url) => None,
                NodeValue::Image(link) if !safe_image(&link.url) => {
                    let mut link = link.clone();
                    link.url = BLOCKED_IMAGE.into();
                    Some(NodeValue::Image(link))
                }
                NodeValue::Image(link) => Some({
                    let mut link = link.clone();
                    link.url = file_resource_url(&link.url,base).map(|url|file_marker(&url,source,local_urls)).unwrap_or_else(||BLOCKED_IMAGE.into());
                    NodeValue::Image(link)
                }),
                NodeValue::Link(link) if !safe_link(&link.url) => {
                    let mut link = link.clone();
                    link.url = "#".into();
                    Some(NodeValue::Link(link))
                }
                NodeValue::Link(link) => match file_resource_url(&link.url,base) {
                    Some(url) => {let mut link=link.clone();link.url=file_marker(&url,source,local_urls);Some(NodeValue::Link(link))}
                    None if nonlocal_link(&link.url) => None,
                    None => {let mut link=link.clone();link.url="#".into();Some(NodeValue::Link(link))}
                },
                _ => None,
            }
        };
        if let Some(value) = replacement { node.data.borrow_mut().value = value; }
    }
}

fn generated_break_count(block:&str,marker:&str)->Option<usize> {
    let mut rest=block;
    let mut count=0;
    loop {
        rest=rest.trim();
        if rest.is_empty() {return (count>0).then_some(count);}
        rest=rest.strip_prefix(marker)?;
        count+=1;
    }
}

fn file_resource_url(value:&str,base:Option<&Url>)->Option<Url> {
    if value.starts_with('#') || value.starts_with('?') || network_path(value) {return None;}
    let url=if Path::new(value).is_absolute() {absolute_file_url(value)?}
    else if let Ok(url)=Url::parse(value) {if url.scheme()!="file" {return None;} url}
    else {base?.join(value).ok()?};
    local_file_reference(value,&url).then_some(url)
}

fn absolute_file_url(value:&str)->Option<Url> {
    let path=if cfg!(windows) {value.replace('\\',"/")} else {value.to_string()};
    let path=path.replace('#',"%23").replace('?',"%3F");
    let uri=if path.as_bytes().get(1)==Some(&b':') {format!("file:///{path}")} else {format!("file://{path}")};
    let path=Url::parse(&uri).ok()?.to_file_path().ok()?;
    Url::from_file_path(path).ok()
}

fn file_marker(url:&Url,source:&str,local_urls:&mut Vec<(String,String)>)->String {
    let marker=loop {
        let marker=format!("https://pureoffice.invalid/pureoffice-local-{}",Uuid::new_v4());
        if !source.contains(&marker)&&!local_urls.iter().any(|(used,_)|used==&marker) {break marker;}
    };
    local_urls.push((marker.clone(),url.to_string()));
    marker
}

fn safe_link(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || network_path(value) { return false; }
    if Path::new(value).is_absolute() { return absolute_file_url(value).is_some_and(|url|local_file(&url)); }
    match Url::parse(value) {
        Ok(url) => matches!(url.scheme(), "http" | "https" | "mailto") || url.scheme() == "file" && local_file_reference(value,&url),
        Err(_) => !value.chars().any(char::is_control),
    }
}

fn safe_image(value: &str) -> bool {
    let value = value.trim();
    if network_path(value) { return false; }
    if Path::new(value).is_absolute() { return absolute_file_url(value).is_some_and(|url|local_file(&url)); }
    match Url::parse(value) {
        Ok(url) => match url.scheme() {
            "file" => local_file_reference(value,&url),
            "data" => safe_data_image(value),
            _ => false,
        },
        Err(_) => !value.chars().any(char::is_control),
    }
}

fn safe_data_image(value:&str)->bool {
    ["data:image/png;", "data:image/jpeg;", "data:image/gif;", "data:image/webp;", "data:image/bmp;", "data:image/avif;"].iter().any(|prefix|value.to_ascii_lowercase().starts_with(prefix))
}

fn nonlocal_link(value:&str)->bool {
    value.starts_with('#')||value.starts_with('?')||Url::parse(value).ok().is_some_and(|url|matches!(url.scheme(),"http"|"https"|"mailto"))
}

fn local_file(url: &Url) -> bool {
    if !url.host_str().is_none_or(|host| host.eq_ignore_ascii_case("localhost")) || !url.username().is_empty() || url.password().is_some() {return false;}
    url.to_file_path().ok().is_some_and(|path|!network_path(&path.to_string_lossy()))
}

fn local_file_reference(value:&str,url:&Url)->bool {
    let excess_slashes=value.split_once(':').filter(|(scheme,_)|scheme.eq_ignore_ascii_case("file")).is_some_and(|(_,path)|path.chars().take_while(|ch|matches!(ch,'/'|'\\')).count()>3);
    !excess_slashes&&local_file(url)
}

fn network_path(value:&str)->bool {
    value.chars().take_while(|ch|matches!(ch,'/'|'\\')).count()>1
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        escaped.push_str(match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => { escaped.push(ch); continue; }
        });
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::{export_html,file_base};

    #[test]
    fn links_to_files_not_in_place_yet_go_to_the_files() {
        let file=std::env::temp_dir().join("图 1.png");let url=url::Url::from_file_path(&file).unwrap();
        let files=[(file,"assets/图 1.png".to_string())];
        let source="![](assets/图%201.png) [文件](<assets/图 1.png>) ![](assets/b.png)\n\n`](assets/图%201.png)`\n";
        for base in [None,Some(std::path::Path::new("/isolated/a.md"))] {
            let html=super::export_html_with_files(source,"",base,&files);
            assert!(html.contains(&format!("src=\"{url}\""))&&html.contains(&format!("href=\"{url}\"")),"{html}");
            assert!(html.contains("<code>](assets/图%201.png)</code>"),"{html}");
            assert_eq!(html.matches("assets/b.png").count(),usize::from(base.is_some()),"{html}");
        }
    }

    #[test]
    fn exports_gfm_and_readable_unicode_html() {
        let html = export_html("# 标题\n\n~~删除~~ **加粗**\n\n- [x] 已完成\n\n| 列 | 值 |\n| :---: | ---: |\n| A | 中文 |\n\n```rust\nfn main() {}\n```\n\nhttps://example.com\n\n注脚[^1]\n\n[^1]: 说明\n", "中文文档", None);
        for expected in ["<h1><a href=\"#标题\" aria-hidden=\"true\" class=\"anchor\" id=\"标题\"></a>标题</h1>", "<del>删除</del>", "<strong>加粗</strong>", "type=\"checkbox\"", "<table>", "align=\"center\"", "align=\"right\"", "th[align=\"center\"],td[align=\"center\"]{text-align:center}", "th[align=\"right\"],td[align=\"right\"]{text-align:right}", "中文", "<pre><code class=\"language-rust\">", "href=\"https://example.com\"", "footnote", "Noto Sans CJK", "color-mix(in srgb", "CanvasText"] { assert!(html.contains(expected), "missing {expected}: {html}"); }
        let stylesheet=html.split("<style>\n").nth(1).unwrap().split("</style>").next().unwrap();
        assert!(!stylesheet.contains('#'));
    }

    #[test]
    fn links_chinese_heading_ids_and_preserves_footnote_ids() {
        let html=export_html("# 清单\n\n[本页链接](#清单)\n\n注脚[^1]\n\n[^1]: 说明\n", "标题", None);
        assert!(html.contains("<h1><a href=\"#清单\" aria-hidden=\"true\" class=\"anchor\" id=\"清单\"></a>清单</h1>"),"{html}");
        assert!(html.contains("<a href=\"#%E6%B8%85%E5%8D%95\">本页链接</a>"),"{html}");
        assert!(html.contains("id=\"fnref-1\""),"{html}");
        assert!(html.contains("<li id=\"fn-1\">"),"{html}");
    }

    #[test]
    fn exports_empty_markdown_as_a_complete_document() {
        let html=export_html("", "", None);
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<meta charset=\"utf-8\">"));
        assert!(html.contains("<body><main>\n\n</main></body>"));
        assert!(!html.contains("<h1>"));
    }

    #[test]
    fn raw_html_and_dangerous_urls_are_inert() {
        let html = export_html("<br>\n<script>alert(1)</script>\n<img src=x onerror=alert(1)>\n<style>body{display:none}</style>\n\n[bad](javascript:alert%281%29) ![remote](https://example.com/p.png) ![svg](data:image/svg+xml,%3Csvg%3E)\n", "Title", None);
        assert!(!html.contains("<script>"));
        assert_eq!(html.matches("<style>").count(), 1);
        assert!(!html.contains("<style>body{display:none}"));
        assert!(!html.contains("<img src=x onerror="));
        assert!(html.contains("&lt;img src=x onerror="));
        assert!(html.contains("&lt;br&gt;"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("href=\"javascript:"));
        assert!(!html.contains("src=\"https://example.com"));
        assert!(!html.contains("src=\"data:image/svg+xml"));
        assert!(html.contains("img-src file: data:"));
        assert!(html.contains("script-src 'none'"));
    }

    #[test]
    fn escapes_title_and_resolves_relative_resources_from_source_file() {
        let path = std::env::temp_dir().join("Pure Office #1").join("文档.md");
        let base=file_base(&path).unwrap();
        let html = export_html("[章节](guide%20%23%E4%B8%80.md) [锚点](#section)\n\n![图片](images/%E5%B0%81%E9%9D%A2%20%231.png)\n", "<题目 & \"引号\" '", Some(&path));
        assert!(html.contains("<title>&lt;题目 &amp; &quot;引号&quot; &#39;</title>"));
        assert!(!html.contains("<base "));
        assert!(html.contains(&format!("href=\"{}\"",base.join("guide%20%23%E4%B8%80.md").unwrap())), "{html}");
        assert!(html.contains("href=\"#section\""), "{html}");
        assert!(html.contains(&format!("src=\"{}\"",base.join("images/%E5%B0%81%E9%9D%A2%20%231.png").unwrap())), "{html}");
        assert!(html.contains("base-uri 'none'"));
    }

    #[test]
    fn visual_document_export_preserves_absolute_path_url_semantics() {
        let path=std::env::temp_dir().join("my dir").join("literal%20 100% #图.png");
        let image=crate::model::Block::new(crate::model::BlockKind::Image {src_kind:"path".into(),src:path.to_string_lossy().into_owned(),width:None,height:None,caption:None,crop:None,wrap:None},crate::model::RichText::default());
        let doc=crate::model::Document {blocks:vec![image],..Default::default()};
        let markdown=crate::markdown::source_export(&doc);
        let expected=url::Url::from_file_path(&path).unwrap();
        assert_eq!(markdown,format!("![]({})\n",path.to_string_lossy().replace(' ',"%20")));
        let html=crate::markdown::export_html_document(&doc,"Visual",None);
        assert!(html.contains(&format!("src=\"{expected}\"")),"{html}");

        let spaced=std::env::temp_dir().join("my dir").join("image.png");
        let encoded=spaced.to_string_lossy().replace(' ',"%20");
        let html=export_html(&format!("![image]({encoded})"),"Encoded",None);
        let expected=url::Url::from_file_path(spaced).unwrap();
        assert!(html.contains(&format!("src=\"{expected}\"")),"{html}");
    }

    #[test]
    fn restores_many_distinct_local_resources_without_prefix_collisions() {
        let mut source=String::from("[literal](https://pureoffice.invalid/pureoffice-local-1)\n\n");
        for n in 0..12 {source.push_str(&format!("[link{n}](docs/file-{n}.md) ![image{n}](assets/image-{n}.png)\n\n"));}
        let path=std::env::temp_dir().join("markdown.md");
        let base=file_base(&path).unwrap();
        let html=export_html(&source,"Many resources",Some(&path));
        for n in 0..12 {
            assert!(html.contains(&format!("href=\"{}\"",base.join(&format!("docs/file-{n}.md")).unwrap())),"missing link{n}: {html}");
            assert!(html.contains(&format!("src=\"{}\"",base.join(&format!("assets/image-{n}.png")).unwrap())),"missing image{n}: {html}");
        }
        assert!(html.contains("href=\"https://pureoffice.invalid/pureoffice-local-1\""));
        assert_eq!(html.matches("pureoffice-local-").count(),1);
    }

    #[cfg(windows)]
    #[test]
    fn resolves_windows_absolute_local_resources() {
        let source=std::env::temp_dir().join("markdown.md");
        let resource=std::env::temp_dir().join("Pure Office #1").join("图片.png");
        let path=resource.to_string_lossy();
        assert!(super::safe_image(&path));
        assert!(super::safe_link(&path));
        assert_eq!(super::file_resource_url(&path,super::file_base(&source).as_ref()),Some(url::Url::from_file_path(resource).unwrap()));
    }

    #[test]
    fn unresolved_relative_resources_are_not_left_to_the_export_location() {
        let html=export_html("[relative](docs/page.md) ![relative](assets/image.png)\n","Relative",None);
        assert!(html.contains("href=\"#\""),"{html}");
        assert!(html.contains("src=\"data:image/gif;base64,"),"{html}");
        assert!(!html.contains("href=\"docs/page.md\""),"{html}");
        assert!(!html.contains("src=\"assets/image.png\""),"{html}");
    }

    #[test]
    fn allows_local_and_raster_data_images_but_not_network_urls() {
        let path=std::env::temp_dir().join("doc.md");
        let expected=file_base(&path).unwrap().join("images/a.png").unwrap();
        let html = export_html("![relative](images/a.png) ![data](data:image/png;base64,AAAA) ![remote](//example.com/a.png)\n", "Images", Some(&path));
        assert!(html.contains(&format!("src=\"{expected}\"")));
        assert!(html.contains("src=\"data:image/png;base64,AAAA\""));
        assert!(!html.contains("src=\"//example.com"));
        assert!(!html.contains("https://example.com"));
        assert!(!html.contains("pureoffice.invalid"));
    }

    #[test]
    fn rejects_hosted_and_network_file_references_inertly() {
        let base=file_base(&std::env::temp_dir().join("source.md"));
        for value in ["//example.invalid/share/image.png",r"\\example.invalid\share\image.png",r"\/example.invalid/share/image.png","file://example.invalid/share/image.png","file:////example.invalid/share/image.png","file:%5C%5Cexample.invalid%5Cshare%5Cimage.png"] {
            assert!(!super::safe_link(value),"{value}");
            assert!(!super::safe_image(value),"{value}");
            assert!(super::file_resource_url(value,base.as_ref()).is_none(),"{value}");
        }
        let html=export_html("[hosted](file://example.invalid/share/doc) ![hosted](file://example.invalid/share/image.png)\n","Hosted",None);
        assert!(html.contains("href=\"#\""),"{html}");
        assert!(html.contains("src=\"data:image/gif;base64,"),"{html}");
        assert!(!html.contains("example.invalid"),"{html}");
    }

    #[test]
    fn visual_line_breaks_render_but_raw_html_stays_escaped() {
        let mut inline_code=crate::model::RichText::default();
        inline_code.push("one\ntwo",crate::model::Marks {code:true,..Default::default()});
        let code_doc=crate::model::Document {blocks:vec![crate::model::Block::new(crate::model::BlockKind::Text,inline_code.clone())],..Default::default()};
        assert_eq!(crate::markdown::source_export(&code_doc),"\x60one<br>two\x60\n");

        let mut table_code=crate::model::RichText::default();
        table_code.push("cell one\ncell two",crate::model::Marks {code:true,..Default::default()});
        let cell=crate::model::TableCell {blocks:vec![crate::model::Block::new(crate::model::BlockKind::Text,table_code)],..crate::model::TableCell::empty()};
        let table=crate::model::Table { column_grid: None, column_revisions: vec![None; 0],col_widths:vec![],col_aligns:vec![],header_rows:0,header_col:false,row_revisions:vec![None],rows:vec![vec![cell]]};
        let mut linked=crate::model::RichText::default();
        linked.push("linked\ntext",crate::model::Marks {link:Some("https://example.invalid/resource".into()),..Default::default()});
        let raw=crate::markdown::source_block("<br>\n<script>alert(1)</script>");
        let doc=crate::model::Document {blocks:vec![
            crate::model::Block::text("\nfirst\n\nsecond\n"),
            crate::model::Block::new(crate::model::BlockKind::Text,inline_code),
            crate::model::Block::new(crate::model::BlockKind::Text,linked),
            crate::model::Block::new(crate::model::BlockKind::Table(table),crate::model::RichText::default()),
            crate::model::Block::new(crate::model::BlockKind::Code {lang:"text".into(),caption:None,wrap:false},crate::model::RichText::plain("fenced\ncode")),
            raw
        ],..Default::default()};
        let html=crate::markdown::export_html_document(&doc,"Breaks",None);
        assert_eq!(html.matches("<br").count(),7,"{html}");
        let paragraph=html.split("<p>").nth(1).unwrap().split("</p>").next().unwrap();
        let normalized:String=paragraph.chars().filter(|ch|!ch.is_whitespace()).collect();
        assert!(normalized.starts_with("<br/>first<br/><br/>second<br/>"),"{html}");
        assert!(html.contains("<code>one</code><br"),"{html}");
        assert!(html.contains("<code>two</code>"),"{html}");
        assert!(html.contains("<code>cell one</code><br"),"{html}");
        assert!(html.contains("<code>cell two</code>"),"{html}");
        assert!(html.contains("href=\"https://example.invalid/resource\""),"{html}");
        assert!(html.contains("fenced\ncode"),"{html}");
        assert!(!html.contains("fenced<br>code"),"{html}");
        assert!(!html.contains("data-pureoffice-generated"),"{html}");
        assert_eq!(html.matches("&lt;br&gt;").count(),1,"{html}");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),"{html}");
        assert!(!html.contains("<script>"),"{html}");
    }

    #[test]
    fn generated_breaks_terminate_autolinks_and_leave_heading_ids_deterministic() {
        let mut heading=crate::model::RichText::default();
        heading.push("Two line\nheading",crate::model::Marks::default());
        let mut autolink=crate::model::RichText::default();
        autolink.push("https://example.invalid\nnext",crate::model::Marks::default());
        let doc=crate::model::Document {blocks:vec![
            crate::model::Block::new(crate::model::BlockKind::Heading {level:1,seq_auto:false},heading),
            crate::model::Block::new(crate::model::BlockKind::Text,autolink),
        ],..Default::default()};
        let first=crate::markdown::export_html_document(&doc,"Breaks",None);
        let second=crate::markdown::export_html_document(&doc,"Breaks",None);
        fn heading_id(html:&str)->&str {html.split("id=\"").nth(1).unwrap().split('\"').next().unwrap()}
        assert_eq!(heading_id(&first),heading_id(&second),"{first}\n{second}");
        assert!(first.contains("href=\"https://example.invalid\""),"{first}");
        assert!(first.contains("</a><br"),"{first}");
        assert!(!first.contains("data-pureoffice-generated"),"{first}");
    }

    #[test]
    fn visual_break_only_blocks_render_generated_breaks() {
        let doc=crate::model::Document {blocks:vec![
            crate::model::Block::text("\n"),
            crate::model::Block::text("\n\n"),
            crate::model::Block::text("\nleading"),
            crate::model::Block::text("trailing\n"),
        ],..Default::default()};
        let html=crate::markdown::export_html_document(&doc,"Breaks",None);
        assert_eq!(html.matches("<br").count(),5,"{html}");
        assert!(!html.contains("data-pureoffice-generated"),"{html}");
    }

    #[test]
    fn wide_tables_scroll_without_character_wrapping() {
        let source="| 姓名 | English header | 年龄 | 地址 | 电话 | 邮箱 | 公司 | 备注 |\n| --- | --- | --- | --- | --- | --- | --- | --- |\n| 张三 | Long English content | 30 | 北京 | 123 | a@example.invalid | Example | 内容 |\n";
        let html=export_html(source,"Wide table",None);
        assert_eq!(html.matches("<th>").count(),8,"{html}");
        assert!(html.contains("width:max-content;min-width:100%;max-width:100%;overflow-x:auto"),"{html}");
        assert!(html.contains("min-width:6em;overflow-wrap:normal;word-break:normal"),"{html}");
    }

    #[test]
    fn visual_inline_code_keeps_backtick_runs() {
        let mut text=crate::model::RichText::default();
        text.push("`one``\ntwo`",crate::model::Marks {code:true,..Default::default()});
        let doc=crate::model::Document {blocks:vec![crate::model::Block::new(crate::model::BlockKind::Text,text)],..Default::default()};
        let html=crate::markdown::export_html_document(&doc,"Code",None);
        assert!(html.contains("<code>`one``</code><br />\n<code>two`</code>"),"{html}");
    }
}
