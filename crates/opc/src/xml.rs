//! Small namespace-tolerant tree for editable DrawingML parts.
use quick_xml::{Reader, events::Event};

#[derive(Clone, Debug, Default)]
pub struct Node { pub name: String, pub attrs: Vec<(String, String)>, pub children: Vec<Node>, pub text: String, pub span: (usize, usize) }
impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> { self.attrs.iter().find(|(k, _)| k.rsplit(':').next() == Some(name)).map(|(_, v)| v.as_str()) }
    pub fn child(&self, name: &str) -> Option<&Self> { self.children.iter().find(|n| n.name == name) }
    pub fn find(&self, name: &str) -> Option<&Self> { if self.name == name { Some(self) } else { self.children.iter().find_map(|n| n.find(name)) } }
    pub fn texts(&self) -> String { let mut s = self.text.clone(); for c in &self.children { s.push_str(&c.texts()); } s }
}

pub fn parse(xml: &str) -> Option<Node> {
    let mut r = Reader::from_str(xml); let mut stack: Vec<Node> = vec![];
    loop { let before = r.buffer_position() as usize; match r.read_event().ok()? {
        Event::Start(e) | Event::Empty(e) => {
            let n = Node { name: String::from_utf8_lossy(e.local_name().as_ref()).into_owned(), attrs: e.attributes().map(|a| { let a = a.ok()?; Some((String::from_utf8_lossy(a.key.as_ref()).into_owned(), a.unescape_value().ok()?.into_owned())) }).collect::<Option<_>>()?, span: (before, r.buffer_position() as usize), ..Default::default() };
            let empty = xml.as_bytes().get(r.buffer_position().saturating_sub(2) as usize) == Some(&b'/');
            if empty { if let Some(p) = stack.last_mut() { p.children.push(n); } else { return Some(n); } } else { stack.push(n); }
        }
        Event::Text(t) => if let Some(p) = stack.last_mut() { p.text.push_str(&t.unescape().ok()?); },
        Event::CData(t) => if let Some(p) = stack.last_mut() { p.text.push_str(std::str::from_utf8(&t).ok()?); },
        Event::End(_) => { let mut n = stack.pop()?; n.span.1 = r.buffer_position() as usize; if let Some(p) = stack.last_mut() { p.children.push(n); } else { return Some(n); } }
        Event::Eof => return None,
        _ => {}
    } }
}

pub fn esc(s: &str) -> String { quick_xml::escape::escape(s).into_owned() }
