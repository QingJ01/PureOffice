//! A tiny element tree for DrawingML fragments, with the byte span of
//! every element in its source so untouched shapes are written back as-is.

use quick_xml::Reader;
use quick_xml::events::Event;

#[derive(Clone, Debug, Default)]
pub struct El {
    /// Qualified name as written (`p:sp`, `a:off`).
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub kids: Vec<El>,
    pub text: String,
    /// Byte range of the whole element in the parsed source.
    pub span: (usize, usize),
}

impl El {
    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }
    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a == k || a.rsplit(':').next() == Some(k)).map(|(_, v)| v.as_str())
    }
    pub fn int(&self, k: &str) -> Option<i64> {
        self.attr(k).and_then(|v| v.parse().ok())
    }
    /// First child with this local name.
    pub fn el(&self, local: &str) -> Option<&El> {
        self.kids.iter().find(|k| k.local() == local)
    }
    pub fn els<'a>(&'a self, local: &'a str) -> impl Iterator<Item = &'a El> + 'a {
        self.kids.iter().filter(move |k| k.local() == local)
    }
    /// Follow a path of local names.
    pub fn path(&self, p: &[&str]) -> Option<&El> {
        p.iter().try_fold(self, |e, n| e.el(n))
    }
    /// The text of every `t` descendant, in order (a paragraph's plain text).
    pub fn find_all_text(&self) -> String {
        let mut out = String::new();
        for k in &self.kids {
            if k.local() == "t" {
                out.push_str(&k.text);
            } else {
                out.push_str(&k.find_all_text());
            }
        }
        out
    }
    /// Depth-first search for the first descendant with this local name.
    pub fn find(&self, local: &str) -> Option<&El> {
        self.kids.iter().find_map(|k| if k.local() == local { Some(k) } else { k.find(local) })
    }
}

/// Where the child `local` of the root is in `xml`, however it is written
/// (`<p:custShowLst />` is a list too).
pub fn child_span(xml: &str, local: &str) -> Option<(usize, usize)> { parse(xml)?.el(local).map(|e| e.span) }

/// Just past the start tag of `e` in the `xml` it was parsed from (a `>` in
/// an attribute's value is not its end), and whether that is all of it
/// (`<p:viewPr/>`).
pub fn start_tag(xml: &str, e: &El) -> (usize, bool) {
    let raw = &xml.as_bytes()[e.span.0..e.span.1];
    let mut quote = None;
    for (i, &c) in raw.iter().enumerate() {
        match quote {
            Some(q) => if c == q { quote = None; },
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == b'>' => return (e.span.0 + i + 1, raw[i - 1] == b'/'),
            None => {}
        }
    }
    (e.span.1, false)
}

/// Parse `xml` into its root element.
pub fn parse(xml: &str) -> Option<El> {
    let mut r = Reader::from_str(xml);
    let mut stack: Vec<El> = vec![];
    loop {
        let before = r.buffer_position() as usize;
        let ev = r.read_event().ok()?;
        let after = r.buffer_position() as usize;
        match ev {
            Event::Start(e) => stack.push(start(&e, before)),
            Event::Empty(e) => {
                let mut el = start(&e, before);
                el.span.1 = after;
                match stack.last_mut() {
                    Some(p) => p.kids.push(el),
                    None => return Some(el),
                }
            }
            Event::Text(t) => {
                if let Some(p) = stack.last_mut() {
                    p.text.push_str(&t.unescape().map(|c| c.into_owned()).unwrap_or_default());
                }
            }
            Event::CData(t) => {
                if let Some(p) = stack.last_mut() {
                    p.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::End(_) => {
                let mut el = stack.pop()?;
                el.span.1 = after;
                match stack.last_mut() {
                    Some(p) => p.kids.push(el),
                    None => return Some(el),
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

fn start(e: &quick_xml::events::BytesStart, at: usize) -> El {
    El {
        name: String::from_utf8_lossy(e.name().as_ref()).into_owned(),
        attrs: e.attributes().flatten().map(|a| (String::from_utf8_lossy(a.key.as_ref()).into_owned(), a.unescape_value().map(|v| v.into_owned()).unwrap_or_default())).collect(),
        kids: vec![],
        text: String::new(),
        span: (at, at),
    }
}

pub use pureoffice_opc::esc;
pub use pureoffice_opc::xml::without_attr;

/// `e` written back as XML (attributes and text escaped).
pub fn to_string(e: &El) -> String {
    let mut s = format!("<{}", e.name);
    for (k, v) in &e.attrs { s.push_str(&format!(" {k}=\"{}\"", esc(v))); }
    if e.kids.is_empty() && e.text.is_empty() { s.push_str("/>"); return s; }
    s.push('>');s.push_str(&esc(&e.text));
    for k in &e.kids { s.push_str(&to_string(k)); }
    s.push_str(&format!("</{}>", e.name));
    s
}
