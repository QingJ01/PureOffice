//! 下载为 → Markdown: DocxXML document model to CommonMark/GFM text.

use crate::model::*;
use std::path::{Path,PathBuf};

mod import;
mod html;
pub use import::{from_markdown, raw_source, raw_preview, source_block};
pub use html::{export_html, export_html_with_files};

/// 导出 Markdown 设置.
#[derive(Default)]
pub struct Options<'a> {
    pub library_root: Option<&'a std::path::Path>,
    /// Titles of the document's child pages (what 子页面列表 shows).
    pub sub_pages: &'a [String],
    /// 所有内容: images are kept, local ones copied into this folder next to
    /// the .md file. None is 仅文本（不含图片和附件）.
    pub assets: Option<&'a str>,
    /// The folder of a file the user edits: pictures that are not the app's own are linked from
    /// there where they are, neither copied nor counted as missing.
    pub link_base: Option<&'a Path>,
}

pub struct Export {
    pub missing: usize,
    pub text: String,
    /// Local image files to copy: (source, path relative to the .md file).
    pub files: Vec<(PathBuf, String)>,
}

#[cfg(test)]
pub fn to_markdown(doc: &Document) -> String {
    export(doc, &Options { assets: Some("assets"), ..Default::default() }).text
}

pub fn export(doc: &Document, opts: &Options) -> Export {
    export_paths(doc,opts,false)
}

pub fn source_export(doc:&Document)->String {
    export_paths(doc,&Options {assets:Some("assets"),..Default::default()},true).text
}

/// Whether Markdown `text` has a link to `rel`, a path of [`Export::files`], however it is escaped.
pub fn links_to(text:&str,rel:&str)->bool {text.contains(rel)||crate::paste::percent_decode(text).contains(rel)}

/// Whether the link `url` is to `rel`, as in [`links_to`].
pub fn same_link(url:&str,rel:&str)->bool {url==rel||crate::paste::percent_decode(url)==rel}

pub fn file_url_path(value:&str)->Option<PathBuf> {
    let url=url::Url::parse(value).ok()?;
    if url.scheme()!="file" {return None;}
    let path=url.to_file_path().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt,OsStringExt};
        let url_path=url.path().as_bytes();
        let encoded_slash=url_path.ends_with(b"%2F")||url_path.ends_with(b"%2f");
        if !url_path.ends_with(b"/") && !encoded_slash {
            let bytes=path.as_os_str().as_bytes();
            if bytes.len()>=3 && bytes.ends_with(b"/") && bytes[bytes.len()-3].is_ascii_alphabetic() && matches!(bytes[bytes.len()-2],b':'|b'|') {
                return Some(PathBuf::from(std::ffi::OsString::from_vec(bytes[..bytes.len()-1].to_vec())));
            }
        }
    }
    Some(path)
}

pub fn export_html_document(doc:&Document,title:&str,source_path:Option<&Path>)->String {
    let source=source_export(doc);
    let break_markup=loop {
        let marker=format!("<br data-pureoffice-generated=\"{}\">",uuid::Uuid::new_v4());
        if !source.contains(&marker) {break marker;}
    };
    let markdown=export_paths_with_break(doc,&Options {assets:Some("assets"),..Default::default()},true,true,&break_markup).text;
    html::export_html_with_break_marker(&markdown,title,source_path,&break_markup)
}

fn export_paths(doc:&Document,opts:&Options,source_paths:bool)->Export {
    export_paths_with_break(doc,opts,source_paths,false,"<br>")
}

fn export_paths_with_break(doc:&Document,opts:&Options,source_paths:bool,html_document_paths:bool,break_markup:&str)->Export {
    let mut w = Writer { opts, files: vec![], missing: 0, source_paths, html_document_paths, break_markup:break_markup.to_string() };
    let mut out = String::new();
    let title = doc.title.text.trim();
    if !title.is_empty() {
        out.push_str(&format!("# {}\n\n", escape(title)));
    }
    out.push_str(&w.blocks(&doc.blocks));
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('\n');
    Export { text: out, files: w.files, missing: w.missing }
}

struct Writer<'a> {
    source_paths: bool,
    html_document_paths: bool,
    missing: usize,
    opts: &'a Options<'a>,
    files: Vec<(PathBuf, String)>,
    break_markup:String,
}

impl Writer<'_> {
    /// Blocks separated by blank lines; consecutive list items stay tight.
    fn blocks(&mut self, bs: &[Block]) -> String {
        let mut out = String::new();
        let mut prev_list = false;
        let mut prev_class = 0u8;
        let mut seq = 0u32;
        for b in bs {
            let list = b.kind.is_list();
            // `-` lists (bullets, tasks) and `1.` lists: a change of marker
            // starts a new list, which needs the blank line.
            let class = match b.kind { BlockKind::Ordered { .. } => 2, _ if list => 1, _ => 0 };
            match &b.kind {
                BlockKind::Ordered { seq: Some(n) } => seq = *n,
                BlockKind::Ordered { seq: None } => seq = if prev_list && seq > 0 { seq + 1 } else { 1 },
                _ => seq = 0,
            }
            let s = self.block(b, seq);
            if s.is_empty() && !list {
                continue;
            }
            if !out.is_empty() {
                out.push_str(if list && prev_list && class == prev_class { "\n" } else { "\n\n" });
            }
            out.push_str(&s);
            prev_list = list;
            prev_class = class;
        }
        out
    }

    fn block(&mut self, b: &Block, seq: u32) -> String {
        let break_markup=self.break_markup.clone();
        let html_document=self.html_document_paths;
        let text = inline(&b.text, &mut |f| self.file_link(f),&break_markup,html_document);
        // List children indent by the marker's width (CommonMark), other
        // nesting by four spaces.
        let pad = match &b.kind {
            BlockKind::Bullet | BlockKind::Todo { .. } => "  ".to_string(),
            BlockKind::Ordered { .. } => " ".repeat(format!("{seq}. ").len()),
            _ => "    ".to_string(),
        };
        let nested = |w: &mut Self, head: String| -> String {
            if b.children.is_empty() {
                return head;
            }
            format!("{head}\n{}", indent(&w.blocks(&b.children), &pad))
        };
        match &b.kind {
            BlockKind::Text => nested(self, text),
            BlockKind::Heading { level, .. } => nested(self, format!("{} {text}", "#".repeat((*level).clamp(1, 6) as usize))),
            BlockKind::Bullet => nested(self, format!("- {text}")),
            BlockKind::Ordered { .. } => nested(self, format!("{seq}. {text}")),
            BlockKind::Todo { done } => nested(self, format!("- [{}] {text}", if *done { "x" } else { " " })),
            BlockKind::Section { .. } => nested(self, text),
            BlockKind::Code { lang, .. } => {
                let lang = if lang.eq_ignore_ascii_case("plain text") { String::new() } else { lang.to_lowercase().replace(' ', "") };
                let fence = if b.text.text.contains("```") { "````" } else { "```" };
                format!("{fence}{lang}\n{}\n{fence}", b.text.text)
            }
            BlockKind::Quote => indent(&self.blocks(&b.children), "> "),
            BlockKind::Callout { emoji, .. } => {
                let body = self.blocks(&b.children);
                indent(&format!("{emoji} {body}"), "> ")
            }
            BlockKind::Divider => "---".into(),
            // 分页符: Markdown has no page concept; keep the marker visible.
            BlockKind::PageBreak => "<!-- page break -->".into(),
            BlockKind::Image { src, caption, .. } => match self.opts.assets {
                Some(dir) => {
                    let alt = caption.clone().unwrap_or_default();
                    format!("![{}]({})", escape(&alt), self.image(src, dir).replace(' ', "%20"))
                }
                None => String::new(),
            },
            // 文本框: Markdown has no box — the body quotes as a note.
            BlockKind::TextBox(_) => indent(&text, "> "),
            BlockKind::Chart(c) => format!("<!-- 图表: {} -->", c.chart.title.replace("--", "—")),
            BlockKind::Table(t) => {let break_markup=self.break_markup.clone();let html_document=self.html_document_paths;table(t, &mut |f| self.file_link(f),&break_markup,html_document)},
            BlockKind::Grid | BlockKind::Column { .. } => self.blocks(&b.children),
            // An add-on block: Markdown has nothing for it.
            BlockKind::Countdown(_) => String::new(),
            BlockKind::File(f) => self.file_link(f).map(|url| format!("[{}]({url})", escape(&f.name))).unwrap_or_else(|| escape(&f.name)),
            BlockKind::SubPageList => {
                self.opts.sub_pages.iter().map(|t| format!("- {}", escape(&crate::model::display_title(t)))).collect::<Vec<_>>().join("\n")
            }
            BlockKind::Raw { tag, .. } if tag=="markdown-source" => raw_source(b).unwrap_or_default(),
            BlockKind::Raw { xml, .. } => match crate::docxml::raw_summary(xml) {
                (text, Some(link)) if crate::paste::link_ok(&link) => {
                    let label=if text.is_empty() {&link} else {&text};
                    let label=if self.html_document_paths {text_with_break_markers(label,&self.break_markup)} else {escape(label)};
                    format!("[{label}]({})",link.replace(' ', "%20"))
                }
                (text, _) if self.html_document_paths => text_with_break_markers(&text,&self.break_markup),
                (text, _) => escape(&text).replace('\n', &self.break_markup),
            },
        }
    }

    fn file_link(&mut self, file: &FileBlock) -> Option<String> {
        let dir = self.opts.assets.filter(|_| file.src_kind == "path")?;
        let link = self.image(&file.src, dir);
        (!link.is_empty()).then(|| link.replace(' ', "%20").replace(')', "%29").replace('(', "%28"))
    }

    /// The link for an image: remote ones stay remote, local files get a
    /// copy in the assets folder (same name, numbered on clashes).
    fn image(&mut self, src: &str, dir: &str) -> String {
        if self.source_paths {return if self.html_document_paths {source_path_link(src)} else {src.to_string()};}
        if src.starts_with("http://") || src.starts_with("https://") {
            return src.to_string();
        }
        if let Some(base) = self.opts.link_base {
            if src.starts_with("data:") { return src.to_string(); }
            let path = Path::new(src);
            let library = self.opts.library_root.map_or_else(crate::store::Store::root_dir, Path::to_path_buf);
            // Of a text kept in the library, what is beside it is its own. The library may also be
            // in a folder of the text's (both in Documents): its pictures are the app's then too.
            let beside = path.is_absolute() && base.is_absolute() && path.starts_with(base)
                && matches!((base.canonicalize(), library.canonicalize()), (Ok(base), Ok(library)) if base.starts_with(&library));
            if beside || crate::store::own_file(&library, src).is_none() {
                return if path.is_absolute() { local_link(base, path) } else { src.to_string() };
            }
        }
        let Some(path) = crate::store::own_file(self.opts.library_root.unwrap_or(&crate::store::Store::root_dir()), src) else { self.missing += 1; return String::new() };
        if let Some((_, rel)) = self.files.iter().find(|(p, _)| *p == path) {
            return rel.clone();
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image").to_string();
        let ext = path.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        let mut rel = format!("{dir}/{stem}{ext}");
        let mut n = 1;
        while self.files.iter().any(|(_, r)| *r == rel) {
            n += 1;
            rel = format!("{dir}/{stem}-{n}{ext}");
        }
        self.files.push((path, rel.clone()));
        rel
    }
}

fn table(t: &Table, files: &mut impl FnMut(&FileBlock) -> Option<String>,break_markup:&str,html_document:bool) -> String {
    let cols = t.rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
    let mut cell = |c: &TableCell| {
        let parts: Vec<String> = c.blocks.iter().map(|b| inline(&b.text, files,break_markup,html_document)).filter(|s| !s.is_empty()).collect();
        parts.join(break_markup).replace('|', "\\|")
    };
    let mut row = |r: &Vec<TableCell>| {
        let mut cells: Vec<String> = r.iter().map(&mut cell).collect();
        cells.resize(cols, String::new());
        format!("| {} |", cells.join(" | "))
    };
    let mut lines = vec![];
    let mut rows = t.rows.iter();
    match rows.next() {
        Some(r) => lines.push(row(r)),
        None => lines.push(row(&vec![])),
    }
    let separator=(0..cols).map(|c|t.markdown_column_align(c)).collect::<Vec<_>>();
    lines.push(format!("|{}",separator.into_iter().map(|align|match align {Some(Align::Left)=>" :--- |",Some(Align::Center)=>" :---: |",Some(Align::Right)=>" ---: |",_=>" --- |"}).collect::<String>()));
    lines.extend(rows.map(row));
    lines.join("\n")
}

fn indent(s: &str, prefix: &str) -> String {
    s.lines()
        .map(|l| if l.is_empty() && prefix.trim().is_empty() { String::new() } else { format!("{prefix}{l}").trim_end().to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '~') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn text_with_break_markers(text:&str,marker:&str)->String {
    text.split('\n').map(escape).collect::<Vec<_>>().join(marker)
}

/// The link from a file in `base` to `path`: relative when they share a folder, else a `file:` URL.
fn local_link(base: &Path, path: &Path) -> String {
    use std::path::Component;
    let plain = |p: &Path| p.components().fold(vec![], |mut out, c| {
        if c == Component::ParentDir && matches!(out.last(), Some(Component::Normal(_))) { out.pop(); } else { out.push(c); }
        out
    }).into_iter().map(|c| c.as_os_str().to_os_string()).collect::<Vec<_>>();
    let parts = match path.strip_prefix(base) {
        Ok(rel) if base.is_absolute() => rel.components().map(|c| c.as_os_str().to_os_string()).collect(),
        _ => {
            let (from, to) = (plain(base), plain(path));
            let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
            let root = path.components().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).count();
            if same <= root { return url::Url::from_file_path(path).map(|u| u.to_string()).unwrap_or_else(|_| path.to_string_lossy().into_owned()); }
            let mut parts = vec!["..".into(); from.len() - same];
            parts.extend_from_slice(&to[same..]);
            parts
        }
    };
    let mut out = String::new();
    for part in parts {
        if !out.is_empty() { out.push('/'); }
        for c in part.to_string_lossy().chars() {
            if c.is_ascii_control() || " %()<>?#&\\:\"'`|".contains(c) { out.push_str(&format!("%{:02X}", c as u32)); } else { out.push(c); }
        }
    }
    out
}

fn source_path_link(src:&str)->String {
    let absolute=Path::new(src).is_absolute();
    if absolute {return url::Url::from_file_path(src).map(|url|url.to_string()).unwrap_or_else(|_|src.to_string());}
    if !absolute&&url::Url::parse(src).is_ok() {return src.to_string();}
    let path=if cfg!(windows) {src.replace('\\',"/")} else {src.to_string()};
    let mut encoded=String::with_capacity(path.len());
    let bytes=path.as_bytes();let mut i=0;
    while i<bytes.len() {
        let byte=bytes[i];
        if byte==b'%'&&i+2<bytes.len()&&bytes[i+1].is_ascii_hexdigit()&&bytes[i+2].is_ascii_hexdigit() {
            encoded.push_str(&path[i..i+3]);i+=3;continue;
        }
        if byte.is_ascii_alphanumeric()||matches!(byte,b'-'|b'.'|b'_'|b'~'|b'/'|b':') {encoded.push(char::from(byte));}
        else {encoded.push_str(&format!("%{byte:02X}"));}
        i+=1;
    }
    if absolute {if path.as_bytes().get(1)==Some(&b':') {format!("file:///{encoded}")} else {format!("file://{encoded}")}} else {encoded}
}

#[derive(PartialEq, Clone, Default)]
struct Md {
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    code: bool,
    link: Option<String>,
}

fn inline(t: &RichText, files: &mut impl FnMut(&FileBlock) -> Option<String>,break_markup:&str,html_document:bool) -> String {
    if html_document {return inline_html(t,files,break_markup);}
    // Merge runs that only differ in marks Markdown can't express (colors).
    let mut runs: Vec<(Md, String)> = vec![];
    for (r, m) in t.spans() {
        let s = match m.inline.as_ref().and_then(Inline::equation) {
            Some(src) => t.text[r].chars().map(|_| format!("${src}$")).collect(),
            None => match &m.inline {
                Some(Inline { kind: InlineKind::File(f), .. }) => t.text[r].chars().map(|_| f.name.clone()).collect(),
                Some(obj) => {
                    // An 打开超链接 button exports as a link.
                    let (text, link) = crate::docxml::raw_summary(&obj.xml);
                    let s = match link.filter(|l| matches!(obj.kind, InlineKind::Button(_)) && crate::paste::link_ok(l)) {
                        Some(l) => format!("[{text}]({l})"),
                        None => text,
                    };
                    t.text[r].chars().map(|_| s.clone()).collect()
                }
                None => t.text[r].to_string(),
            },
        };
        let file_link = m.inline.as_ref().and_then(|obj| match &obj.kind { InlineKind::File(f) => files(f), _ => None });
        let md = Md {
            bold: m.bold,
            italic: m.italic,
            strike: m.strike,
            underline: m.underline,
            code: m.code,
            link: file_link.or_else(|| m.link.clone().filter(|url| crate::paste::link_ok(url))),
        };
        match runs.last_mut() {
            Some((last, text)) if *last == md => text.push_str(&s),
            _ => runs.push((md, s)),
        }
    }
    let mut out = String::new();
    for (m, s) in runs {
        if s.is_empty() {
            continue;
        }
        // Emphasis markers must hug the text: keep outer spaces outside.
        let body = s.trim();
        let lead = &s[..s.len() - s.trim_start().len()];
        let trail = &s[s.trim_end().len()..];
        if body.is_empty() {
            out.push_str(&s);
            continue;
        }
        let mut x = if m.code {
            let tick = if body.contains('`') { "``" } else { "`" };
            format!("{tick}{body}{tick}")
        } else {
            escape(body)
        };
        if m.underline {
            x = format!("<u>{x}</u>");
        }
        if m.strike {
            x = format!("~~{x}~~");
        }
        if m.italic {
            x = format!("*{x}*");
        }
        if m.bold {
            x = format!("**{x}**");
        }
        if let Some(url) = &m.link {
            x = format!("[{x}]({})", url.replace(' ', "%20").replace(')', "%29"));
        }
        out.push_str(lead);
        out.push_str(&x);
        out.push_str(trail);
    }
    out.replace('\n', break_markup)
}

fn code_span(text:&str)->String {
    let tick=char::from(96);
    let fence=tick.to_string().repeat(text.split(|ch|ch!=tick).map(str::len).max().unwrap_or(0)+1);
    let pad=if text.starts_with(tick)||text.ends_with(tick)||(text.starts_with(' ')&&text.ends_with(' ')&&!text.chars().all(|ch|ch==' ')) {" "} else {""};
    format!("{fence}{pad}{text}{pad}{fence}")
}

fn inline_html(t:&RichText,files:&mut impl FnMut(&FileBlock)->Option<String>,break_token:&str)->String {
    let mut runs:Vec<(Md,String)>=vec![];
    for (r,m) in t.spans() {
        let text=match m.inline.as_ref().and_then(Inline::equation) {
            Some(src)=>t.text[r].chars().map(|_|format!("${src}$")).collect(),
            None=>match &m.inline {
                Some(Inline {kind:InlineKind::File(f),..})=>t.text[r].chars().map(|_|f.name.clone()).collect(),
                Some(obj)=>{
                    let (text,link)=crate::docxml::raw_summary(&obj.xml);
                    let text=match link.filter(|l|matches!(obj.kind,InlineKind::Button(_))&&crate::paste::link_ok(l)) {
                        Some(link)=>format!("[{text}]({link})"),
                        None=>text,
                    };
                    t.text[r].chars().map(|_|text.clone()).collect()
                }
                None=>t.text[r].to_string(),
            },
        };
        let file_link=m.inline.as_ref().and_then(|obj|match &obj.kind {InlineKind::File(f)=>files(f),_=>None});
        let md=Md {bold:m.bold,italic:m.italic,strike:m.strike,underline:m.underline,code:m.code,link:file_link.or_else(||m.link.clone().filter(|url|crate::paste::link_ok(url)))};
        match runs.last_mut() {
            Some((last,value)) if *last==md=>value.push_str(&text),
            _=>runs.push((md,text)),
        }
    }
    let mut out=String::new();
    for (marks,text) in runs {
        if text.is_empty() {continue;}
        let body=text.trim();
        let lead=&text[..text.len()-text.trim_start().len()];
        let trail=&text[text.trim_end().len()..];
        if body.is_empty() {out.push_str(&text.replace('\n',break_token));continue;}
        let mut content=if marks.code {
            body.split('\n').map(|part|if part.is_empty() {String::new()} else {code_span(part)}).collect::<Vec<_>>().join(break_token)
        } else {
            text_with_break_markers(body,break_token)
        };
        if marks.underline {content=format!("<u>{content}</u>");}
        if marks.strike {content=format!("~~{content}~~");}
        if marks.italic {content=format!("*{content}*");}
        if marks.bold {content=format!("**{content}**");}
        if let Some(url)=&marks.link {content=format!("[{content}]({})",url.replace(' ',"%20").replace(')',"%29"));}
        out.push_str(&lead.replace('\n',break_token));
        out.push_str(&content);
        out.push_str(&trail.replace('\n',break_token));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_is_the_users_own_file_is_linked_where_it_is() {
        let root = std::env::temp_dir().join(format!("pureoffice-md-link-{}", uuid::Uuid::new_v4()));
        let (dir, library) = (root.join("proj/docs"), root.join("library"));
        for d in [&dir, &library.join("assets")] { std::fs::create_dir_all(d).unwrap(); }
        std::fs::write(library.join("assets/own.png"), b"own").unwrap();
        let of = |src: String, base: &Path| {
            let b = Block::new(BlockKind::Image { src_kind: "src".into(), src, width: None, height: None, caption: Some("图".into()), crop: None, wrap: None }, RichText::default());
            let out = export(&Document { blocks: vec![b], ..Default::default() }, &Options { assets: Some("assets"), library_root: Some(&library), link_base: Some(base), ..Default::default() });
            assert_eq!(out.missing, 0);
            (out.text.trim_end().to_string(), out.files.len())
        };
        let at = |p: &Path| p.to_string_lossy().into_owned();
        for (file, link) in [(dir.join("img").join("图 (1)#%.png"), "img/图%20%281%29%23%25.png"), (dir.join("..").join("a.png"), "../a.png"), (root.join("proj").join("b.png"), "../b.png")] {
            assert_eq!(of(at(&file), &dir), (format!("![图]({link})"), 0), "{file:?}");
        }
        assert_eq!(of("gone.png".into(), &dir), ("![图](gone.png)".into(), 0));
        assert_eq!(of("data:image/png;base64,AA==".into(), &dir), ("![图](data:image/png;base64,AA==)".into(), 0));
        assert_eq!(of("assets/own.png".into(), &dir), ("![图](assets/own.png)".into(), 1), "the app's own is copied");
        assert_eq!(of(at(&library.join("assets/own.png")), &root), ("![图](assets/own.png)".into(), 1), "also when the library is beside the text");
        assert_eq!(of(at(&library.join("assets/own.png")), &library), ("![图](assets/own.png)".into(), 0), "a text in the library has it beside it");
        let away = dir.join("a.png");
        assert_eq!(of(at(&away), Path::new("")), (format!("![图]({})", url::Url::from_file_path(&away).unwrap()), 0), "a text without a file yet");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inline_attachments_export_links_and_copies_including_tables() {
        let root = std::env::temp_dir().join(format!("pureoffice-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/report (1).pdf"), b"pdf").unwrap();
        let file = FileBlock { src_kind: "path".into(), src: "assets/report (1).pdf".into(), name: "Report [1]".into(), view: FileView::Card };
        let mut text = RichText::plain("before ");
        text.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(InlineKind::File(file))), ..Default::default() });
        text.push(" after", Marks::default());
        let mut table = Table { column_grid: None, column_revisions: vec![None; 0], col_widths: vec![], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], rows: vec![vec![TableCell::empty()]] };
        table.rows[0][0].blocks = vec![Block::new(BlockKind::Text, text.clone())];
        let doc = Document { blocks: vec![Block::new(BlockKind::Text, text), Block::new(BlockKind::Table(table), RichText::default())], ..Default::default() };
        let out = export(&doc, &Options { assets: Some("out.assets"), library_root: Some(&root), ..Default::default() });
        assert_eq!(out.files.len(), 1);
        assert_eq!(out.missing, 0);
        assert_eq!(out.text.matches("[Report \\[1\\]](out.assets/report%20%281%29.pdf)").count(), 2);
        let plain = export(&doc, &Options { library_root: Some(&root), ..Default::default() });
        assert!(plain.files.is_empty());
        assert!(!plain.text.contains("out.assets"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exports_common_blocks() {
        let mut bold = RichText::plain("a ");
        bold.push("bold ", Marks { bold: true, ..Default::default() });
        bold.push("link", Marks { link: Some("https://x.y".into()), ..Default::default() });
        let doc = Document {
            title: RichText::plain("标题"),
            blocks: vec![
                Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("小节")),
                Block::new(BlockKind::Text, bold),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("one"))
                    .with_children(vec![Block::new(BlockKind::Bullet, RichText::plain("sub"))]),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("two")),
                Block::new(BlockKind::Todo { done: true }, RichText::plain("done")),
                Block::new(BlockKind::Code { lang: "Rust".into(), caption: None, wrap: false }, RichText::plain("fn main() {}")),
                Block::new(BlockKind::Quote, RichText::default()).with_children(vec![Block::text("q")]),
                Block::new(BlockKind::Divider, RichText::default()),
            ],
            ..Default::default()
        };
        let md = to_markdown(&doc);
        assert_eq!(
            md,
            "# 标题\n\n## 小节\n\na **bold** [link](https://x.y)\n\n1. one\n   - sub\n2. two\n\n- [x] done\n\n```rust\nfn main() {}\n```\n\n> q\n\n---\n"
        );
    }

    #[test]
    fn exports_tables() {
        let cell = |s: &str| TableCell { blocks: vec![Block::text(s)], ..TableCell::empty() };
        let t = Table { column_grid: None, column_revisions: vec![None; 0], col_widths: vec![], col_aligns: vec![], header_rows: 1, header_col: false, row_revisions: vec![None; 2], rows: vec![vec![cell("a"), cell("b|c")], vec![cell("1")]] };
        assert_eq!(table(&t, &mut |_| None,"<br>",false), "| a | b\\|c |\n| --- | --- |\n| 1 |  |");
    }

    #[test]
    fn source_export_preserves_imported_absolute_and_encoded_image_paths() {
        let path=std::env::temp_dir().join("pureoffice-image.png");
        let absolute=if cfg!(windows) {url::Url::from_file_path(&path).unwrap().to_string()} else {path.to_string_lossy().into_owned()};
        let literal_percent=url::Url::from_file_path(std::env::temp_dir().join("my%20dir/image.png")).unwrap();
        let source=format!("![]({absolute})\n\n![](assets/my%20dir/image.png)\n\n![]({literal_percent})\n");
        let blocks=from_markdown(&source);
        assert_eq!(blocks.len(),3,"{blocks:?}");
        assert!(blocks.iter().all(|block|matches!(block.kind,BlockKind::Image {..})),"{blocks:?}");
        let doc=Document {blocks,..Default::default()};
        assert_eq!(source_export(&doc),source);
    }

    #[cfg(unix)]
    #[test]
    fn file_url_path_preserves_unix_filenames_and_directory_slashes() {
        use std::os::unix::ffi::{OsStrExt,OsStringExt};
        let mut root_name=format!("pureoffice-file-url-{}",uuid::Uuid::new_v4()).into_bytes();
        // A non-UTF-8 byte where the file system takes one (APFS only stores UTF-8 names).
        if !cfg!(target_os = "macos") { root_name.push(0xff); }
        let root=std::env::temp_dir().join(std::ffi::OsString::from_vec(root_name));
        std::fs::create_dir_all(&root).unwrap();
        for (name,encoded) in [("a:","a%3A"),("b|","b%7C")] {
            let native=root.join(name);
            std::fs::write(&native,b"resource").unwrap();
            let file_url=url::Url::from_file_path(&native).unwrap().to_string();
            let encoded_url=file_url.replace(name,encoded);
            for candidate in [&file_url,&encoded_url] {
                let resolved=file_url_path(candidate).unwrap();
                assert_eq!(resolved.as_os_str().as_bytes(),native.as_os_str().as_bytes(),"{candidate}");
                assert!(resolved.is_file(),"{candidate} -> {resolved:?}");
            }
        }
        let directory_url=url::Url::from_directory_path(&root).unwrap();
        let directory=file_url_path(directory_url.as_str()).unwrap();
        assert!(directory.as_os_str().as_bytes().ends_with(b"/"));
        assert_eq!(file_url_path("file:///").unwrap().as_os_str().as_bytes(),b"/");
        let regular=root.join("regular");
        std::fs::write(&regular,b"resource").unwrap();
        let regular_url=url::Url::from_file_path(&regular).unwrap().to_string();
        assert!(regular.is_file());
        for slash in ["%2F","%2f"] {
            let candidate=format!("{regular_url}{slash}");
            let resolved=file_url_path(&candidate).unwrap();
            let mut expected=regular.as_os_str().as_bytes().to_vec();
            expected.push(b'/');
            assert_eq!(resolved.as_os_str().as_bytes(),expected.as_slice(),"{candidate}");
            assert!(!resolved.is_file(),"{candidate} -> {resolved:?}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod round_trip {
    use super::*;

    /// Opening a .md file and saving it unchanged gives back the same text
    /// for the constructs the Markdown component edits.
    #[test]
    fn markdown_file_round_trips() {
        let src = "# 周报\n\n本周完成了 **表格组件** 和 *Markdown* 组件，`code` 与 ~~删除~~。\n\n- 外壳重构\n- 命令搜索\n  - 嵌套\n\n1. 第一\n2. 第二\n\n- [ ] 待办\n- [x] 完成\n\n> 引用\n\n| 项目 | 状态 |\n| --- | --- |\n| 表格 | 完成 |\n\n```rust\nfn main() {}\n```\n\n---\n\n[链接](https://example.com)\n";
        let blocks = crate::paste::markdown_to_blocks(src, crate::paste::Off { file: true, ..Default::default() });
        let doc = Document { blocks, ..Default::default() };
        let out = export(&doc, &Options { assets: Some("assets"), ..Default::default() }).text;
        assert_eq!(out, src);
    }
}
