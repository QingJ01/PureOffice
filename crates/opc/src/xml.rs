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

/// Where attribute `name` is in the start tag opening `tag`, in either kind
/// of quotes: from the space before it past its closing quote, and its value.
fn attr_span(tag: &str, name: &str) -> Option<((usize, usize), (usize, usize))> {
    let b = tag.as_bytes();
    let skip = |mut i: usize| { while b.get(i).is_some_and(u8::is_ascii_whitespace) { i += 1; } i };
    let mut i = b.iter().position(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'))?;
    loop {
        let (from, key) = (i, skip(i));
        i = key;
        while b.get(i).is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'=' | b'>' | b'/')) { i += 1; }
        let end = i;
        i = skip(i);
        if end == key || b.get(i) != Some(&b'=') { return None; }
        i = skip(i + 1);
        let quote = *b.get(i).filter(|q| matches!(q, b'"' | b'\''))?;
        let at = i + 1;
        i = at + b[at..].iter().position(|&c| c == quote)?;
        if &tag[key..end] == name { return Some(((from, i + 1), (at, i))); }
        i += 1;
    }
}

/// The value of `name` in a start tag, as written (entities stay).
pub fn raw_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> { attr_span(tag, name).map(|(_, (a, b))| &tag[a..b]) }

/// The start tag without `name`; rewriting an attribute never leaves two of it.
pub fn without_attr(tag: &str, name: &str) -> String {
    let mut s = tag.to_string();
    if let Some(((a, b), _)) = attr_span(tag, name) { s.replace_range(a..b, ""); }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_are_found_in_either_kind_of_quotes() {
        let tag = "<a:theme xmlns:a='urn:a'\n  title=' name=\"no\" ' name = 'It&apos;s > this' x:name=\"q\"";
        assert_eq!((raw_attr(tag, "name"), raw_attr(tag, "x:name"), raw_attr(tag, "xmlns:a"), raw_attr(tag, "a")), (Some("It&apos;s > this"), Some("q"), Some("urn:a"), None));
        assert_eq!(without_attr(tag, "name"), "<a:theme xmlns:a='urn:a'\n  title=' name=\"no\" ' x:name=\"q\"");
        for tag in ["<c", "<c/>", "<xf><alignment name=\"1\"/></xf>", "<c r='A1'/>", "<c name", "<c name=x>", "<c name=\"x"] { assert_eq!(without_attr(tag, "name"), tag); }
        assert_eq!((without_attr("<c s=\"1\"/>", "s"), without_attr("<c r=\"A1\" s='1'", "s")), ("<c/>".into(), "<c r=\"A1\"".into()));
    }
}
