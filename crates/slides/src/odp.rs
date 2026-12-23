//! Read-only OpenDocument Presentation import into the editable slide model.

use crate::{Align, Anchor, Kind, Para, Presentation, Run, Shape, TextBody, EMU_PER_PT};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;
use quick_xml::events::Event;
use std::collections::{HashMap, HashSet};

const ODP_MIME: &str = "application/vnd.oasis.opendocument.presentation";
const SOURCE_PART: &str = "ppt/pureoffice/source.odp";
const SOURCE_CT: &str = "application/vnd.oasis.opendocument.presentation";
const MAX_PAGES: usize = 1000;
const MAX_REPEAT: usize = 1000;
const MAX_TABLE_CELLS: usize = 100_000;
const MAX_XML_DEPTH: usize = 256;

const NAMESPACES: &[(&str, &str)] = &[
    ("urn:oasis:names:tc:opendocument:xmlns:office:1.0", "office"),
    ("urn:oasis:names:tc:opendocument:xmlns:style:1.0", "style"),
    ("urn:oasis:names:tc:opendocument:xmlns:drawing:1.0", "draw"),
    ("urn:oasis:names:tc:opendocument:xmlns:text:1.0", "text"),
    ("urn:oasis:names:tc:opendocument:xmlns:presentation:1.0", "presentation"),
    ("urn:oasis:names:tc:opendocument:xmlns:table:1.0", "table"),
    ("urn:oasis:names:tc:opendocument:xmlns:manifest:1.0", "manifest"),
    ("urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0", "fo"),
    ("urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0", "svg"),
    ("http://www.w3.org/1999/xlink", "xlink"),
    ("urn:oasis:names:tc:opendocument:xmlns:animation:1.0", "anim"),
    ("http://www.w3.org/XML/1998/namespace", "xml"),
];

#[derive(Clone, Debug)]
enum Part {
    Element(Node),
    Text(String),
}

#[derive(Clone, Debug)]
struct Node {
    name: String,
    attrs: HashMap<String, String>,
    children: Vec<Part>,
}

impl Node {
    fn local(&self) -> &str {
        self.name.rsplit_once('}').map(|(_, local)| local).unwrap_or_else(|| self.name.rsplit(':').next().unwrap_or(&self.name))
    }

    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).map(String::as_str)
    }

    fn element(&self, name: &str) -> Option<&Node> {
        self.children.iter().find_map(|part| match part {
            Part::Element(node) if node.name == name => Some(node),
            _ => None,
        })
    }

    fn elements<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter_map(move |part| match part {
            Part::Element(node) if node.name == name => Some(node),
            _ => None,
        })
    }

    fn descendants<'a>(&'a self, name: &'a str, out: &mut Vec<&'a Node>) {
        for part in &self.children {
            if let Part::Element(node) = part {
                if node.name == name {
                    out.push(node);
                }
                node.descendants(name, out);
            }
        }
    }
}

fn attach(root: &mut Option<Node>, stack: &mut [Node], node: Node) -> Result<(), String> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(Part::Element(node));
    } else if root.is_none() {
        *root = Some(node);
    } else {
        return Err("ODP XML has multiple root elements".into());
    }
    Ok(())
}

fn parse_xml(xml: &str) -> Result<Node, String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut root = None;
    let mut stack = Vec::new();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(event) => {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(format!("ODP XML nesting depth exceeds {MAX_XML_DEPTH}"));
                }
                let (namespace, _) = reader.resolve_element(event.name());
                let node = start_node(&event, &reader, namespace)?;
                stack.push(node);
            }
            Event::Empty(event) => {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(format!("ODP XML nesting depth exceeds {MAX_XML_DEPTH}"));
                }
                let (namespace, _) = reader.resolve_element(event.name());
                attach(&mut root, &mut stack, start_node(&event, &reader, namespace)?)?;
            }
            Event::Text(text) => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(Part::Text(text.unescape().map_err(|e| e.to_string())?.into_owned()));
                }
            }
            Event::CData(text) => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(Part::Text(String::from_utf8_lossy(&text).into_owned()));
                }
            }
            Event::End(_) => {
                let node = stack.pop().ok_or_else(|| "ODP XML has an unmatched closing tag".to_string())?;
                attach(&mut root, &mut stack, node)?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err("ODP XML has unclosed elements".into());
    }
    root.ok_or_else(|| "ODP XML is empty".into())
}

fn start_node(event: &quick_xml::events::BytesStart<'_>, reader: &NsReader<&[u8]>, namespace: ResolveResult<'_>) -> Result<Node, String> {
    let mut attrs = HashMap::new();
    for attr in event.attributes().with_checks(false) {
        let attr = attr.map_err(|e| e.to_string())?;
        let (namespace, local) = reader.resolve_attribute(attr.key);
        attrs.insert(canonical_name(namespace, local.as_ref()), attr.unescape_value().map_err(|e| e.to_string())?.into_owned());
    }
    let (_, local) = reader.resolve_element(event.name());
    let name = canonical_name(namespace, local.as_ref());
    Ok(Node { name, attrs, children: vec![] })
}

fn canonical_name(namespace: ResolveResult<'_>, local: &[u8]) -> String {
    let local = String::from_utf8_lossy(local);
    match namespace {
        ResolveResult::Unbound => local.into_owned(),
        ResolveResult::Bound(namespace) => {
            let uri = String::from_utf8_lossy(namespace.as_ref());
            match NAMESPACES.iter().find_map(|(known, prefix)| (*known == uri.as_ref()).then_some(*prefix)) {
                Some(prefix) => format!("{prefix}:{local}"),
                None => format!("{{{uri}}}{local}"),
            }
        }
        ResolveResult::Unknown(prefix) => format!("{{?{}}}{local}", String::from_utf8_lossy(&prefix)),
    }
}

#[derive(Clone, Default)]
struct Props {
    fill: Option<Option<u32>>,
    line: Option<Option<(u32, f32)>>,
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    color: Option<u32>,
    font: Option<String>,
    align: Option<Align>,
    anchor: Option<Anchor>,
    unsupported: Vec<String>,
}

impl Props {
    fn overlay(&mut self, other: &Props) {
        if other.fill.is_some() { self.fill = other.fill; }
        if other.line.is_some() { self.line = other.line; }
        if other.size.is_some() { self.size = other.size; }
        if other.bold.is_some() { self.bold = other.bold; }
        if other.italic.is_some() { self.italic = other.italic; }
        if other.underline.is_some() { self.underline = other.underline; }
        if other.color.is_some() { self.color = other.color; }
        if other.font.is_some() { self.font = other.font.clone(); }
        if other.align.is_some() { self.align = other.align; }
        if other.anchor.is_some() { self.anchor = other.anchor; }
        self.unsupported.extend(other.unsupported.iter().cloned());
    }
}

#[derive(Clone, Default)]
struct StyleDef {
    parent: Option<String>,
    props: Props,
}

#[derive(Default)]
struct Styles {
    named: HashMap<(String, String), StyleDef>,
    defaults: HashMap<String, Props>,
    page_layouts: HashMap<String, (i64, i64)>,
    masters: HashMap<String, String>,
    fonts: HashMap<String, String>,
}

impl Styles {
    fn add_document(&mut self, root: &Node) {
        self.collect(root);
    }

    fn collect(&mut self, node: &Node) {
        match node.name.as_str() {
            "style:style" => {
                if let (Some(name), Some(family)) = (node.attr("style:name"), node.attr("style:family")) {
                    self.named.insert((family.to_string(), name.to_string()), StyleDef {
                        parent: node.attr("style:parent-style-name").map(str::to_string),
                        props: parse_props(node),
                    });
                }
            }
            "style:default-style" => {
                if let Some(family) = node.attr("style:family") {
                    self.defaults.insert(family.to_string(), parse_props(node));
                }
            }
            "style:page-layout" => {
                if let Some(name) = node.attr("style:name")
                    && let Some(properties) = node.element("style:page-layout-properties")
                    && let (Some(width), Some(height)) = (properties.attr("fo:page-width").and_then(parse_length), properties.attr("fo:page-height").and_then(parse_length))
                    && width > 0 && height > 0
                {
                    self.page_layouts.insert(name.to_string(), (width, height));
                }
            }
            "style:master-page" => {
                if let (Some(name), Some(layout)) = (node.attr("style:name"), node.attr("style:page-layout-name")) {
                    self.masters.insert(name.to_string(), layout.to_string());
                }
            }
            "style:font-face" => {
                if let (Some(name), Some(font)) = (node.attr("style:name"), node.attr("svg:font-family")) {
                    self.fonts.insert(name.to_string(), font.trim_matches(['\'', '"']).to_string());
                }
            }
            _ => {}
        }
        for part in &node.children {
            if let Part::Element(child) = part {
                self.collect(child);
            }
        }
    }

    fn resolve(&self, name: Option<&str>, family: &str) -> Props {
        let mut chain = Vec::new();
        let mut current = name.map(str::to_string);
        let mut seen = HashSet::new();
        let mut cycle = false;
        while let Some(style_name) = current {
            if !seen.insert(style_name.clone()) || seen.len() > 64 {
                cycle = true;
                break;
            }
            let Some(def) = self.named.get(&(family.to_string(), style_name)) else { break };
            chain.push(def.props.clone());
            current = def.parent.clone();
        }
        let mut props = self.defaults.get(family).cloned().unwrap_or_default();
        for own in chain.into_iter().rev() {
            props.overlay(&own);
        }
        if let Some(name) = name
            && !self.named.contains_key(&(family.to_string(), name.to_string()))
        {
            props.unsupported.push(format!("missing {family} style {name:?}"));
        }
        if cycle {
            props.unsupported.push(format!("{family} style inheritance cycle was truncated"));
        }
        if let Some(font) = props.font.clone()
            && let Some(face) = self.fonts.get(&font)
        {
            props.font = Some(face.clone());
        }
        props
    }

    fn page_size(&self, page: &Node) -> Option<(i64, i64)> {
        let master = page.attr("draw:master-page-name")?;
        let layout = self.masters.get(master)?;
        self.page_layouts.get(layout).copied()
    }
}

fn parse_props(style: &Node) -> Props {
    let mut out = Props::default();
    for part in &style.children {
        let Part::Element(properties) = part else { continue };
        match properties.name.as_str() {
            "style:graphic-properties" => {
                if let Some(fill) = properties.attr("draw:fill") {
                    out.fill = match fill {
                        "none" => Some(None),
                        "solid" => match properties.attr("draw:fill-color").and_then(parse_color) {
                            Some(color) => Some(Some(color)),
                            None => {
                                out.unsupported.push("solid fill without a valid color".into());
                                Some(None)
                            }
                        },
                        other => {
                            out.unsupported.push(format!("fill style {other}"));
                            None
                        }
                    };
                }
                if let Some(stroke) = properties.attr("draw:stroke") {
                    out.line = match stroke {
                        "none" => Some(None),
                        "solid" => properties.attr("svg:stroke-color").and_then(parse_color).map(|color| {
                            let width = properties.attr("svg:stroke-width").and_then(parse_length).map(|n| n as f32 / EMU_PER_PT as f32).unwrap_or(0.75);
                            Some((color, width.max(0.)))
                        }).or_else(|| {
                            out.unsupported.push("solid line without a valid color".into());
                            Some(None)
                        }),
                        other => {
                            out.unsupported.push(format!("stroke style {other}"));
                            None
                        }
                    };
                }
                out.anchor = properties.attr("draw:textarea-vertical-align").map(|value| match value {
                    "middle" => Anchor::Middle,
                    "bottom" => Anchor::Bottom,
                    _ => Anchor::Top,
                });
            }
            "style:drawing-page-properties" => {
                if let Some(fill) = properties.attr("draw:fill") {
                    out.fill = match fill {
                        "none" => Some(None),
                        "solid" => match properties.attr("draw:fill-color").and_then(parse_color) {
                            Some(color) => Some(Some(color)),
                            None => {
                                out.unsupported.push("solid page fill without a valid color".into());
                                Some(None)
                            }
                        },
                        other => {
                            out.unsupported.push(format!("page fill style {other}"));
                            None
                        }
                    };
                }
            }
            "style:text-properties" => {
                out.size = properties.attr("fo:font-size").and_then(parse_length).map(|n| n as f32 / EMU_PER_PT as f32).filter(|size| size.is_finite());
                if properties.attr("fo:font-size").is_some() && out.size.is_none() {
                    out.unsupported.push("font size unit".into());
                }
                out.bold = properties.attr("fo:font-weight").map(|value| value == "bold" || value.parse::<u16>().is_ok_and(|weight| weight >= 600));
                out.italic = properties.attr("fo:font-style").map(|value| matches!(value, "italic" | "oblique"));
                out.underline = properties.attr("style:text-underline-style").map(|value| value != "none");
                out.color = properties.attr("fo:color").and_then(parse_color);
                out.font = properties.attr("style:font-name").map(str::to_string);
            }
            "style:paragraph-properties" => {
                out.align = properties.attr("fo:text-align").map(|value| match value {
                    "center" => Align::Center,
                    "end" | "right" => Align::Right,
                    "justify" => Align::Justify,
                    _ => Align::Left,
                });
            }
            _ => {}
        }
    }
    out
}

fn parse_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

fn parse_length(text: &str) -> Option<i64> {
    let value = text.trim();
    let units = [("cm", 360_000.), ("mm", 36_000.), ("in", 914_400.), ("pt", 12_700.), ("px", 9_525.), ("pc", 152_400.), ("q", 9_000.), ("m", 36_000_000.)];
    let lower = value.to_ascii_lowercase();
    let (number, factor) = units.iter().find_map(|(unit, factor)| lower.strip_suffix(unit).map(|n| (n.trim(), factor)))?;
    let result = number.parse::<f64>().ok()? * factor;
    (result.is_finite() && result.abs() <= i64::MAX as f64).then(|| result.round() as i64)
}

#[derive(Clone, Copy, Default)]
struct Transform {
    sx: f64,
    sy: f64,
    tx: f64,
    ty: f64,
}

impl Transform {
    fn identity() -> Self {
        Self { sx: 1., sy: 1., tx: 0., ty: 0. }
    }

    fn compose(self, local: Self) -> Self {
        Self { sx: self.sx * local.sx, sy: self.sy * local.sy, tx: self.sx * local.tx + self.tx, ty: self.sy * local.ty + self.ty }
    }

    fn map(self, x: f64, y: f64) -> (f64, f64) {
        (x * self.sx + self.tx, y * self.sy + self.ty)
    }

    fn rect(self, x: i64, y: i64, w: i64, h: i64) -> (i64, i64, i64, i64, bool, bool) {
        let (x1, y1) = self.map(x as f64, y as f64);
        let (x2, y2) = self.map(x.saturating_add(w) as f64, y.saturating_add(h) as f64);
        let left = x1.min(x2);
        let top = y1.min(y2);
        (
            left.round() as i64,
            top.round() as i64,
            (x2 - x1).abs().round() as i64,
            (y2 - y1).abs().round() as i64,
            x2 < x1,
            y2 < y1,
        )
    }
}

fn warning(warnings: &mut Vec<String>, page: usize, message: impl AsRef<str>) {
    warnings.push(format!("Page {}: {}", page + 1, message.as_ref()));
}

fn transform(text: Option<&str>, object: &str, page: usize, warnings: &mut Vec<String>) -> Transform {
    let mut out = Transform::identity();
    let mut rest = text.unwrap_or("").trim();
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim();
        let Some(close) = rest[open + 1..].find(')') else {
            warning(warnings, page, "malformed draw:transform was ignored");
            break;
        };
        let args: Vec<&str> = rest[open + 1..open + 1 + close].split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
        match name {
            "translate" if !args.is_empty() => {
                let x = args[0].parse::<f64>().ok().filter(|v| v.is_finite()).or_else(|| parse_length(args[0]).map(|n| n as f64));
                let y = args.get(1).and_then(|s| s.parse::<f64>().ok().filter(|v| v.is_finite()).or_else(|| parse_length(s).map(|n| n as f64)));
                let x = x.unwrap_or_else(|| {
                    warning(warnings, page, "invalid draw:transform translation; zero was used");
                    0.
                });
                let y = y.unwrap_or_else(|| {
                    if args.len() > 1 {
                        warning(warnings, page, "invalid draw:transform translation; zero was used");
                    }
                    0.
                });
                out.tx += out.sx * x;
                out.ty += out.sy * y;
            }
            "scale" if !args.is_empty() => {
                let x = args[0].parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or_else(|| {
                    warning(warnings, page, "invalid draw:transform scale; 1 was used");
                    1.
                });
                let y = args.get(1).and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or_else(|| {
                    if args.len() > 1 {
                        warning(warnings, page, "invalid draw:transform scale; the horizontal scale was reused");
                    }
                    x
                });
                out.sx *= x;
                out.sy *= y;
                out.tx *= x;
                out.ty *= y;
            }
            "rotate" => warning(warnings, page, format!("rotation on {object} was not imported")),
            _ => warning(warnings, page, format!("draw:transform operation {name} was not applied")),
        }
        rest = rest[open + close + 2..].trim();
    }
    out
}

fn repeat_count(node: &Node, attr: &str, limit: usize, warnings: &mut Vec<String>, page: usize) -> usize {
    let count = match node.attr(attr) {
        Some(value) => match value.parse::<usize>() {
            Ok(count) => count.max(1),
            Err(_) => {
                warning(warnings, page, format!("invalid {attr}={value:?}; one instance was used"));
                1
            }
        },
        None => 1,
    };
    if count > limit {
        warning(warnings, page, format!("{attr}={count} was limited to {limit}"));
    }
    count.min(limit)
}

fn collect_paragraphs<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
    if matches!(node.name.as_str(), "text:p" | "text:h") {
        out.push(node);
        return;
    }
    for part in &node.children {
        if let Part::Element(child) = part {
            collect_paragraphs(child, out);
        }
    }
}

fn push_run(out: &mut Vec<Run>, text: &str, props: &Props) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.size == props.size
        && last.bold == props.bold.unwrap_or(false)
        && last.italic == props.italic.unwrap_or(false)
        && last.underline == props.underline.unwrap_or(false)
        && last.color == props.color
        && last.font == props.font
    {
        last.text.push_str(text);
        return;
    }
    out.push(Run {
        text: text.into(),
        size: props.size,
        bold: props.bold.unwrap_or(false),
        italic: props.italic.unwrap_or(false),
        underline: props.underline.unwrap_or(false),
        color: props.color,
        font: props.font.clone(),
        ..Default::default()
    });
}

fn inline_runs(node: &Node, inherited: &Props, styles: &Styles, out: &mut Vec<Run>, warnings: &mut Vec<String>, page: usize) {
    for part in &node.children {
        match part {
            Part::Text(text) => push_run(out, text, inherited),
            Part::Element(child) => match child.name.as_str() {
                "text:s" => {
                    let count = repeat_count(child, "text:c", 1024, warnings, page);
                    push_run(out, &" ".repeat(count), inherited);
                }
                "text:tab" => push_run(out, "\t", inherited),
                "text:line-break" => push_run(out, "\n", inherited),
                "text:span" => {
                    let mut props = inherited.clone();
                    let style = styles.resolve(child.attr("text:style-name"), "text");
                    for unsupported in &style.unsupported {
                        warning(warnings, page, format!("unsupported text style {unsupported} was omitted"));
                    }
                    props.overlay(&style);
                    inline_runs(child, &props, styles, out, warnings, page);
                }
                "text:a" => {
                    if let Some(href) = child.attr("xlink:href") {
                        if href.contains("://") || href.starts_with("//") {
                            warning(warnings, page, "external text link target was not imported");
                        } else {
                            warning(warnings, page, "text hyperlink target was not preserved");
                        }
                    }
                    inline_runs(child, inherited, styles, out, warnings, page);
                }
                "text:page-number" | "text:page-count" | "text:date" | "text:time" => {
                    warning(warnings, page, format!("dynamic field {} was omitted", child.name));
                }
                _ => {
                    if child.name.starts_with("text:") {
                        warning(warnings, page, format!("inline element {} was imported as text only", child.name));
                    }
                    inline_runs(child, inherited, styles, out, warnings, page);
                }
            },
        }
    }
}

fn text_body(node: &Node, graphic: &Props, styles: &Styles, warnings: &mut Vec<String>, page: usize) -> TextBody {
    let mut paragraphs = Vec::new();
    collect_paragraphs(node, &mut paragraphs);
    let mut body = TextBody { paras: vec![], anchor: graphic.anchor.unwrap_or_default(), scale: 1., color: graphic.color.unwrap_or(0), own_color: crate::Hint(graphic.color.is_some()), ..Default::default() };
    for paragraph in paragraphs {
        let mut props = graphic.clone();
        let style = styles.resolve(paragraph.attr("text:style-name"), "paragraph");
        for unsupported in &style.unsupported {
            warning(warnings, page, format!("unsupported paragraph style {unsupported} was omitted"));
        }
        props.overlay(&style);
        let mut runs = Vec::new();
        inline_runs(paragraph, &props, styles, &mut runs, warnings, page);
        body.paras.push(Para {
            runs,
            align: props.align.unwrap_or_default(),
            level: 0,
            bullet: false,
            def_size: props.size.unwrap_or(18.),
            inherited: None,
            ..Default::default()
        });
    }
    body
}

fn mapped_rect(node: &Node, tr: Transform, warnings: &mut Vec<String>, page: usize) -> (i64, i64, i64, i64, bool, bool) {
    if node.name != "draw:g" {
        for key in ["svg:x", "svg:y", "svg:width", "svg:height"] {
            if node.attr(key).is_none() {
                warning(warnings, page, format!("shape geometry {key} is missing; zero was used"));
            }
        }
    }
    let mut get = |key: &str| -> i64 {
        match node.attr(key) {
            Some(value) => match parse_length(value) {
                Some(value) => value,
                None => {
                    warning(warnings, page, format!("invalid ODF length {key}={value:?}; zero was used"));
                    0
                }
            },
            None => 0,
        }
    };
    let x = get("svg:x");
    let y = get("svg:y");
    let w = get("svg:width").max(0);
    let h = get("svg:height").max(0);
    tr.rect(x, y, w, h)
}

fn apply_style(shape: &mut Shape, style: &Props, warnings: &mut Vec<String>, page: usize) {
    shape.fill = style.fill.unwrap_or(None);
    shape.line = style.line.unwrap_or(None);
    for unsupported in &style.unsupported {
        warning(warnings, page, format!("unsupported graphic style {unsupported} was omitted"));
    }
}

fn table_rows(table: &Node, styles: &Styles, graphic: &Props, warnings: &mut Vec<String>, page: usize) -> Vec<Vec<TextBody>> {
    fn find_rows<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
        if out.len() >= MAX_TABLE_CELLS {
            return;
        }
        if node.name == "table:table-row" {
            out.push(node);
            return;
        }
        for part in &node.children {
            if let Part::Element(child) = part
                && child.name != "table:table"
            {
                find_rows(child, out);
            }
        }
    }
    let mut source_rows = Vec::new();
    find_rows(table, &mut source_rows);
    if source_rows.len() >= MAX_TABLE_CELLS {
        warning(warnings, page, "table row expansion was limited to 100000 cells");
    }
    let mut out: Vec<Vec<TextBody>> = Vec::new();
    let mut total = 0usize;
    for row in source_rows {
        let row_repeat = repeat_count(row, "table:number-rows-repeated", MAX_REPEAT, warnings, page);
        let mut cells = Vec::new();
        for part in &row.children {
            let Part::Element(cell) = part else { continue };
            if !matches!(cell.name.as_str(), "table:table-cell" | "table:covered-table-cell") {
                continue;
            }
            let cell_repeat = repeat_count(cell, "table:number-columns-repeated", MAX_REPEAT, warnings, page);
            let body = text_body(cell, graphic, styles, warnings, page);
            for _ in 0..cell_repeat.min(MAX_TABLE_CELLS.saturating_sub(cells.len())) {
                cells.push(body.clone());
            }
            if cells.len() >= MAX_TABLE_CELLS {
                warning(warnings, page, "table expansion was limited to 100000 cells");
                break;
            }
        }
        if cells.is_empty() {
            continue;
        }
        let allowed_rows = MAX_TABLE_CELLS.saturating_sub(total) / cells.len().max(1);
        let rows = row_repeat.min(allowed_rows);
        for _ in 0..rows {
            total = total.saturating_add(cells.len());
            out.push(cells.clone());
        }
        if rows < row_repeat {
            warning(warnings, page, "table expansion was limited to 100000 cells");
            break;
        }
    }
    out
}

fn media_path(href: &str) -> Option<&str> {
    if href.is_empty() || href.contains("://") || href.starts_with("//") || href.starts_with('/') || href.starts_with("data:") || href.starts_with('#') || href.contains('\\') {
        return None;
    }
    let path = href.strip_prefix("./").unwrap_or(href);
    (!path.split('/').any(|part| part == ".." || part.is_empty())).then_some(path)
}

fn shape_name(node: &Node, fallback: &str) -> String {
    node.attr("draw:name").or_else(|| node.attr("svg:desc")).unwrap_or(fallback).to_string()
}

fn geometry(node: &Node, transform: Transform, warnings: &mut Vec<String>, page: usize) -> (i64, i64, i64, i64, bool, bool) {
    if node.name == "draw:line" {
        let mut get = |key: &str| -> i64 {
            match node.attr(key).and_then(parse_length) {
                Some(value) => value,
                None => {
                    warning(warnings, page, format!("line coordinate {key} is missing or invalid"));
                    0
                }
            }
        };
        let (x1, y1) = transform.map(get("svg:x1") as f64, get("svg:y1") as f64);
        let (x2, y2) = transform.map(get("svg:x2") as f64, get("svg:y2") as f64);
        return (
            x1.min(x2).round() as i64,
            y1.min(y2).round() as i64,
            (x2 - x1).abs().round() as i64,
            (y2 - y1).abs().round() as i64,
            x2 < x1,
            y2 < y1,
        );
    }
    let (x, y, w, h, flip_h, flip_v) = mapped_rect(node, transform, warnings, page);
    (x, y, w, h, flip_h, flip_v)
}

fn apply_node_style(shape: &mut Shape, node: &Node, styles: &Styles, warnings: &mut Vec<String>, page: usize) -> Props {
    let style = styles.resolve(node.attr("draw:style-name"), "graphic");
    apply_style(shape, &style, warnings, page);
    style
}

fn image_shape(node: &Node, pres: &mut Presentation, slide_ix: usize, id: u32, transform: Transform, style: &Props, pkg: &pureoffice_opc::Package, warnings: &mut Vec<String>, page: usize) -> Option<Shape> {
    let image = node.element("draw:image")?;
    let Some(href) = image.attr("xlink:href") else {
        warning(warnings, page, "image without xlink:href was omitted");
        return None;
    };
    let Some(path) = media_path(href) else {
        warning(warnings, page, format!("external or unsafe image reference {href:?} was not followed"));
        return None;
    };
    let Some(bytes) = pkg.get(path) else {
        warning(warnings, page, format!("embedded image {path:?} is missing from the ODP package"));
        return None;
    };
    if bytes.is_empty() {
        warning(warnings, page, format!("embedded image {path:?} is empty"));
        return None;
    }
    let ext = path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp") {
        warning(warnings, page, format!("image format {ext:?} may not render in PPTX"));
    }
    let (part, rel) = pres.add_image(slide_ix, bytes.to_vec(), if ext.is_empty() { "bin" } else { &ext });
    let (x, y, w, h, flip_h, flip_v) = geometry(node, transform, warnings, page);
    let mut shape = Shape::new(id, &shape_name(node, "Picture"), "rect", (x, y, w, h));
    shape.kind = Kind::Picture;
    shape.image = Some(part);
    shape.embed = Some(rel);
    shape.fill = style.fill.unwrap_or(None);
    shape.line = style.line.unwrap_or(None);
    shape.flip_h = flip_h;
    shape.flip_v = flip_v;
    shape.dirty = true;
    for unsupported in &style.unsupported {
        warning(warnings, page, format!("unsupported graphic style {unsupported} was omitted"));
    }
    Some(shape)
}

fn import_shape(node: &Node, parent: Transform, pres: &mut Presentation, slide_ix: usize, next_id: &mut u32, pkg: &pureoffice_opc::Package, styles: &Styles, warnings: &mut Vec<String>, page: usize) -> Option<Shape> {
    let local = transform(node.attr("draw:transform"), node.local(), page, warnings);
    let tr = parent.compose(local);
    match node.name.as_str() {
        "draw:g" => {
            let mut children = Vec::new();
            for part in &node.children {
                if let Part::Element(child) = part
                    && let Some(shape) = import_shape(child, tr, pres, slide_ix, next_id, pkg, styles, warnings, page)
                {
                    children.push(shape);
                }
            }
            if children.is_empty() {
                warning(warnings, page, "empty group was omitted");
                return None;
            }
            let id = *next_id;
            *next_id = next_id.saturating_add(1);
            let (mut x, mut y, mut w, mut h, flip_h, flip_v) = geometry(node, tr, warnings, page);
            if w == 0 || h == 0 {
                let x1 = children.iter().map(|s| s.x).min().unwrap_or(0);
                let y1 = children.iter().map(|s| s.y).min().unwrap_or(0);
                let x2 = children.iter().map(|s| s.x.saturating_add(s.w)).max().unwrap_or(x1);
                let y2 = children.iter().map(|s| s.y.saturating_add(s.h)).max().unwrap_or(y1);
                x = x1;
                y = y1;
                w = x2.saturating_sub(x1);
                h = y2.saturating_sub(y1);
            }
            let mut shape = Shape::new(id, &shape_name(node, "Group"), "rect", (x, y, w, h));
            shape.kind = Kind::Group;
            shape.children = children;
            shape.flip_h = flip_h;
            shape.flip_v = flip_v;
            shape.dirty = true;
            apply_node_style(&mut shape, node, styles, warnings, page);
            Some(shape)
        }
        "draw:frame" => {
            let graphic = styles.resolve(node.attr("draw:style-name"), "graphic");
            let image = node.element("draw:image");
            let text_box = node.element("draw:text-box");
            let table = node.element("table:table");
            let known = usize::from(image.is_some()) + usize::from(text_box.is_some()) + usize::from(table.is_some());
            if known == 0 {
                warning(warnings, page, "frame without text, table, or embedded image was omitted");
                return None;
            }
            if known > 1 {
                warning(warnings, page, "frame has multiple payloads; only the first was imported");
            }
            let id = *next_id;
            *next_id = next_id.saturating_add(1);
            if image.is_some() {
                return image_shape(node, pres, slide_ix, id, tr, &graphic, pkg, warnings, page);
            }
            if let Some(table) = table {
                let (x, y, w, h, flip_h, flip_v) = geometry(node, tr, warnings, page);
                let mut shape = Shape::new(id, &shape_name(node, "Table"), "rect", (x, y, w, h));
                shape.kind = Kind::Table;
                shape.table = table_rows(table, styles, &graphic, warnings, page);
                if shape.table.is_empty() {
                    warning(warnings, page, "empty table was omitted");
                    return None;
                }
                shape.flip_h = flip_h;
                shape.flip_v = flip_v;
                shape.dirty = true;
                apply_style(&mut shape, &graphic, warnings, page);
                return Some(shape);
            }
            let text_box = text_box.expect("known text box");
            let (x, y, w, h, flip_h, flip_v) = geometry(node, tr, warnings, page);
            let mut shape = Shape::new(id, &shape_name(node, "TextBox"), "rect", (x, y, w, h));
            shape.text = Some(text_body(text_box, &graphic, styles, warnings, page));
            shape.flip_h = flip_h;
            shape.flip_v = flip_v;
            shape.dirty = true;
            apply_style(&mut shape, &graphic, warnings, page);
            Some(shape)
        }
        "draw:rect" | "draw:ellipse" | "draw:line" => {
            let id = *next_id;
            *next_id = next_id.saturating_add(1);
            let geom = match node.name.as_str() {
                "draw:ellipse" => "ellipse",
                "draw:line" => "line",
                _ => "rect",
            };
            let (x, y, w, h, flip_h, flip_v) = geometry(node, tr, warnings, page);
            let mut shape = Shape::new(id, &shape_name(node, geom), geom, (x, y, w, h));
            shape.flip_h = flip_h;
            shape.flip_v = flip_v;
            shape.text = node.element("draw:text-box").map(|text| {
                let graphic = styles.resolve(node.attr("draw:style-name"), "graphic");
                text_body(text, &graphic, styles, warnings, page)
            }).or_else(|| node.elements("text:p").next().map(|_| {
                let graphic = styles.resolve(node.attr("draw:style-name"), "graphic");
                text_body(node, &graphic, styles, warnings, page)
            }));
            shape.dirty = true;
            apply_node_style(&mut shape, node, styles, warnings, page);
            Some(shape)
        }
        "table:table" => {
            let id = *next_id;
            *next_id = next_id.saturating_add(1);
            let (x, y, w, h, flip_h, flip_v) = geometry(node, tr, warnings, page);
            let graphic = styles.resolve(node.attr("draw:style-name"), "graphic");
            let mut shape = Shape::new(id, &shape_name(node, "Table"), "rect", (x, y, w, h));
            shape.kind = Kind::Table;
            shape.table = table_rows(node, styles, &graphic, warnings, page);
            if shape.table.is_empty() {
                warning(warnings, page, "empty table was omitted");
                return None;
            }
            shape.flip_h = flip_h;
            shape.flip_v = flip_v;
            shape.dirty = true;
            apply_style(&mut shape, &graphic, warnings, page);
            Some(shape)
        }
        "presentation:notes" | "draw:page-thumbnail" | "draw:glue-point" => None,
        _ => {
            if node.name.starts_with("draw:") || node.name.starts_with("table:") || node.name.starts_with("presentation:") {
                warning(warnings, page, format!("unsupported object {} was omitted", node.name));
            }
            None
        }
    }
}

fn page_shapes(page_node: &Node, pres: &mut Presentation, slide_ix: usize, pkg: &pureoffice_opc::Package, styles: &Styles, warnings: &mut Vec<String>, page: usize) {
    let mut shapes = Vec::new();
    let mut next_id = pres.next_shape_id(slide_ix);
    for part in &page_node.children {
        let Part::Element(node) = part else { continue };
        if node.name == "presentation:notes" || node.name == "draw:page-thumbnail" || node.name == "draw:glue-point" {
            continue;
        }
        if node.name == "draw:layer" {
            for child in &node.children {
                if let Part::Element(child) = child
                    && let Some(shape) = import_shape(child, Transform::identity(), pres, slide_ix, &mut next_id, pkg, styles, warnings, page)
                {
                    shapes.push(shape);
                }
            }
        } else if let Some(shape) = import_shape(node, Transform::identity(), pres, slide_ix, &mut next_id, pkg, styles, warnings, page) {
            shapes.push(shape);
        }
    }
    pres.slides[slide_ix].shapes = shapes;
    pres.slides[slide_ix].dirty = true;
}

fn page_notes(page: &Node, styles: &Styles, warnings: &mut Vec<String>, page_ix: usize) -> String {
    let mut notes = Vec::new();
    page.descendants("presentation:notes", &mut notes);
    notes.into_iter().flat_map(|node| {
        let mut paras = Vec::new();
        collect_paragraphs(node, &mut paras);
        paras.into_iter().map(|p| {
            let empty = Props::default();
            text_body(p, &empty, styles, warnings, page_ix).plain()
        }).collect::<Vec<_>>()
    }).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

fn has_element(node: &Node, name: &str) -> bool {
    if node.name == name {
        return true;
    }
    node.children.iter().any(|part| matches!(part, Part::Element(child) if has_element(child, name)))
}

fn has_animation(node: &Node) -> bool {
    node.name.starts_with("anim:") || node.name == "presentation:animations"
        || node.children.iter().any(|part| matches!(part, Part::Element(child) if has_animation(child)))
}

fn is_draw_object(node: &Node) -> bool {
    node.name.starts_with("draw:") && matches!(
        node.local(),
        "caption" | "circle" | "connector" | "custom-shape" | "ellipse" | "frame" | "g" | "line" | "measure" | "object" | "object-ole" | "path" | "plugin" | "polygon" | "polyline" | "rect"
    )
}

fn has_master_drawing(node: &Node, in_master: bool) -> bool {
    let in_master = in_master || node.name == "style:master-page";
    (in_master && is_draw_object(node))
        || node.children.iter().any(|part| matches!(part, Part::Element(child) if has_master_drawing(child, in_master)))
}

/// Import an ODP package into an editable presentation. Warnings describe
/// content that cannot be represented by the current slide model.
pub fn import(bytes: &[u8]) -> Result<(Presentation, Vec<String>), String> {
    let pkg = pureoffice_opc::Package::read(bytes).map_err(|e| format!("invalid ODP package: {e}"))?;
    let mime = pkg.text("mimetype").unwrap_or_default();
    if mime.trim() != ODP_MIME {
        return Err("package is not an OpenDocument Presentation".into());
    }
    let manifest = pkg.text("META-INF/manifest.xml").ok_or_else(|| "ODP package is missing META-INF/manifest.xml".to_string())?;
    let manifest = parse_xml(&manifest).map_err(|e| format!("invalid ODP manifest: {e}"))?;
    if manifest.name != "manifest:manifest" {
        return Err("invalid ODP manifest root".into());
    }
    if has_element(&manifest, "manifest:encryption-data") {
        return Err("encrypted ODP presentations are not supported".into());
    }
    let valid_root = manifest.elements("manifest:file-entry").any(|entry| {
        entry.attr("manifest:full-path") == Some("/") && entry.attr("manifest:media-type") == Some(ODP_MIME)
    });
    let has_content = manifest.elements("manifest:file-entry").any(|entry| entry.attr("manifest:full-path") == Some("content.xml"));
    if !valid_root || !has_content {
        return Err("invalid ODP manifest entries".into());
    }
    let content = pkg.text("content.xml").ok_or_else(|| "ODP package is missing content.xml".to_string())?;
    let content = parse_xml(&content).map_err(|e| format!("invalid ODP content.xml: {e}"))?;
    let presentation = content.element("office:body").and_then(|body| body.element("office:presentation")).ok_or_else(|| "ODP content has no office:body/office:presentation".to_string())?;
    let mut pages: Vec<&Node> = presentation.elements("draw:page").collect();
    if pages.is_empty() {
        return Err("ODP presentation contains no draw:page slides".into());
    }
    let mut warnings = Vec::new();
    if pages.len() > MAX_PAGES {
        warning(&mut warnings, MAX_PAGES - 1, format!("presentation contains {} pages; only the first {MAX_PAGES} were imported", pages.len()));
        pages.truncate(MAX_PAGES);
    }
    let mut styles = Styles::default();
    let mut animations_present = has_animation(&content);
    let mut master_drawing_present = false;
    if let Some(xml) = pkg.text("styles.xml") {
        match parse_xml(&xml) {
            Ok(root) => {
                animations_present |= has_animation(&root);
                master_drawing_present = has_master_drawing(&root, false);
                styles.add_document(&root);
            }
            Err(e) => warnings.push(format!("styles.xml could not be parsed: {e}")),
        }
    } else {
        warnings.push("ODP package has no styles.xml; default styles were used".into());
    }
    if animations_present {
        warnings.push("ODP animations were detected and were not imported".into());
    }
    if master_drawing_present {
        warnings.push("ODP master-page drawing objects were detected and were not imported".into());
    }
    styles.add_document(&content);

    let mut pres = Presentation::new();
    let first_size = pages.first().and_then(|page| styles.page_size(page));
    if let Some((width, height)) = first_size {
        pres.set_size(width, height);
    } else {
        warnings.push("ODP page layout size was missing or invalid; 16:9 default size was used".into());
    }
    for (page_ix, page) in pages.iter().enumerate() {
        let size = styles.page_size(page);
        if page_ix > 0 && size.is_some() && size != first_size {
            warning(&mut warnings, page_ix, "different page dimensions cannot be represented in one PPTX deck; the first page size was used");
        }
        if page_ix == 0 {
            pres.slides[0].shapes.clear();
        } else {
            let ix = pres.add_slide(None, None);
            if ix != page_ix {
                warning(&mut warnings, page_ix, "slide ordering was adjusted by the PPTX engine");
            }
            pres.slides[page_ix].shapes.clear();
        }
        let page_style = styles.resolve(page.attr("draw:style-name"), "drawing-page");
        if let Some(color) = page_style.fill.flatten() {
            pres.slides[page_ix].bg = Some(color);
        }
        apply_style_warnings(&page_style, &mut warnings, page_ix);
        page_shapes(page, &mut pres, page_ix, &pkg, &styles, &mut warnings, page_ix);
        pres.slides[page_ix].notes = page_notes(page, &styles, &mut warnings, page_ix);
        pres.slides[page_ix].notes_dirty = !pres.slides[page_ix].notes.is_empty();
    }
    pres.order_dirty = true;
    pres.pkg.put(SOURCE_PART, bytes.to_vec(), Some(SOURCE_CT));
    Ok((pres, warnings))
}

fn apply_style_warnings(style: &Props, warnings: &mut Vec<String>, page: usize) {
    for unsupported in &style.unsupported {
        warning(warnings, page, format!("unsupported page style {unsupported} was omitted"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deterministic_part(len:usize,mut state:u64)->Vec<u8>{
        let mut bytes=Vec::with_capacity(len);
        for _ in 0..len {
            state^=state<<13;state^=state>>7;state^=state<<17;
            bytes.push(state as u8);
        }
        bytes
    }

    fn oversized_source() -> Vec<u8> {
        let mut pkg=pureoffice_opc::Package::read(&package(MANIFEST)).unwrap();
        let part_bytes=33*1024*1024;
        pkg.put("Pictures/budget-a.bin",deterministic_part(part_bytes,0x1234_5678_9abc_def1),Some("application/octet-stream"));
        pkg.put("Pictures/budget-b.bin",deterministic_part(part_bytes,0xfedc_ba98_7654_3211),Some("application/octet-stream"));
        assert!(pkg.parts.iter().all(|(_,bytes)|bytes.len()<64*1024*1024));
        let bytes=pkg.write();
        assert!(bytes.len()>64*1024*1024&&bytes.len()<256*1024*1024);
        bytes
    }

    fn first_slide_text(presentation:&Presentation)->String {
        presentation.slides[0].shapes.iter().find_map(|shape|shape.text.as_ref().map(|text|text.plain())).unwrap()
    }

    const CONTENT: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0">
 <office:automatic-styles>
  <style:style style:name="paragraphBase" style:family="paragraph"><style:text-properties fo:font-size="18pt" fo:font-weight="bold"/></style:style>
  <style:style style:name="body" style:family="paragraph" style:parent-style-name="paragraphBase"><style:paragraph-properties fo:text-align="center"/></style:style>
  <style:style style:name="accentBase" style:family="text"><style:text-properties style:text-underline-style="solid"/></style:style>
  <style:style style:name="accent" style:family="text" style:parent-style-name="accentBase"><style:text-properties fo:font-size="12pt" fo:font-style="italic" fo:color="#C00000" style:font-name="OfficeFont"/></style:style>
  <style:style style:name="boxBase" style:family="graphic"><style:graphic-properties draw:fill="solid" draw:fill-color="#AABBCC"/></style:style>
  <style:style style:name="box" style:family="graphic" style:parent-style-name="boxBase"><style:graphic-properties draw:stroke="solid" svg:stroke-color="#112233" svg:stroke-width="2pt" draw:textarea-vertical-align="middle"/></style:style>
 </office:automatic-styles>
 <office:body><office:presentation>
  <draw:page draw:name="First" draw:master-page-name="Default">
   <draw:frame draw:name="Text frame" draw:style-name="box" svg:x="1cm" svg:y="2cm" svg:width="10cm" svg:height="4cm"><draw:text-box><text:p text:style-name="body">alpha <text:span text:style-name="accent">beta</text:span><text:s text:c="2"/><text:tab/><text:line-break/>omega</text:p></draw:text-box></draw:frame>
   <draw:rect draw:name="Rectangle" draw:style-name="box" svg:x="2cm" svg:y="3cm" svg:width="4cm" svg:height="2cm"/>
   <draw:g draw:name="Group" draw:transform="translate(1cm,1cm)"><draw:ellipse draw:name="Nested ellipse" svg:x="1cm" svg:y="2cm" svg:width="1cm" svg:height="1cm"/></draw:g>
   <draw:frame draw:name="Image" svg:x="4cm" svg:y="5cm" svg:width="2cm" svg:height="2cm"><draw:image xlink:href="Pictures/pixel.png"/></draw:frame>
   <draw:frame draw:name="Table" svg:x="1cm" svg:y="7cm" svg:width="8cm" svg:height="3cm"><table:table><table:table-row><table:table-cell><text:p>A</text:p></table:table-cell><table:table-cell><text:p>B</text:p></table:table-cell></table:table-row><table:table-row><table:table-cell><text:p>C</text:p></table:table-cell><table:table-cell><text:p>D</text:p></table:table-cell></table:table-row></table:table></draw:frame>
   <presentation:notes><draw:page><draw:frame><draw:text-box><text:p>Speaker note</text:p></draw:text-box></draw:frame></draw:page></presentation:notes>
  </draw:page>
  <draw:page draw:name="Second" draw:master-page-name="Default"><draw:line draw:name="Diagonal" svg:x1="1cm" svg:y1="1cm" svg:x2="4cm" svg:y2="3cm"/><draw:plugin draw:name="Unsupported"/></draw:page>
 </office:presentation></office:body>
</office:document-content>"##;

    const STYLES: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0">
 <office:font-face-decls><style:font-face style:name="OfficeFont" svg:font-family="'Noto Sans'"/></office:font-face-decls>
 <office:automatic-styles><style:page-layout style:name="wide"><style:page-layout-properties fo:page-width="28cm" fo:page-height="15.75cm"/></style:page-layout></office:automatic-styles>
 <office:master-styles><style:master-page style:name="Default" style:page-layout-name="wide"/></office:master-styles>
</office:document-styles>"##;

    const MANIFEST: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.presentation"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"##;

    const PIXEL: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 96, 0, 2, 0, 0, 5, 0, 1, 165, 246, 69, 64, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    fn package_with(manifest: &str, content: &str, styles: &str) -> Vec<u8> {
        let mut pkg = pureoffice_opc::Package::new();
        pkg.put("mimetype", ODP_MIME.as_bytes().to_vec(), None);
        pkg.put("META-INF/manifest.xml", manifest.as_bytes().to_vec(), None);
        pkg.put("content.xml", content.as_bytes().to_vec(), None);
        pkg.put("styles.xml", styles.as_bytes().to_vec(), None);
        pkg.put("Pictures/pixel.png", PIXEL.to_vec(), None);
        pkg.write()
    }

    fn package(manifest: &str) -> Vec<u8> {
        package_with(manifest, CONTENT, STYLES)
    }

    fn alias_prefixes(xml: &str) -> String {
        let mut aliased = xml.to_string();
        for (prefix, alias) in [
            ("office", "o"),
            ("style", "st"),
            ("text", "tx"),
            ("table", "tb"),
            ("draw", "d"),
            ("fo", "f"),
            ("svg", "sv"),
            ("xlink", "xl"),
            ("presentation", "p"),
            ("manifest", "m"),
            ("animation", "am"),
        ] {
            aliased = aliased
                .replace(&format!("xmlns:{prefix}="), &format!("xmlns:{alias}="))
                .replace(&format!("<{prefix}:"), &format!("<{alias}:"))
                .replace(&format!("</{prefix}:"), &format!("</{alias}:"))
                .replace(&format!(" {prefix}:"), &format!(" {alias}:"));
        }
        aliased
    }

    #[test]
    fn imports_styled_slides_media_tables_notes_and_preserves_source() {
        let source = package(MANIFEST);
        let (mut presentation, warnings) = import(&source).unwrap();
        assert_eq!(presentation.size, (10_080_000, 5_670_000));
        assert_eq!(presentation.slides.len(), 2);
        assert!(warnings.iter().any(|w| w.contains("unsupported object draw:plugin")));

        let first = &presentation.slides[0];
        let text_shape = first.shapes.iter().find(|shape| shape.name == "Text frame").unwrap();
        assert_eq!((text_shape.x, text_shape.y, text_shape.w, text_shape.h), (360_000, 720_000, 3_600_000, 1_440_000));
        assert_eq!(text_shape.fill, Some(0xAABBCC));
        assert_eq!(text_shape.line, Some((0x112233, 2.)));
        let text = text_shape.text.as_ref().unwrap();
        assert_eq!(text.anchor, Anchor::Middle);
        assert_eq!(text.paras[0].align, Align::Center);
        assert_eq!(text.plain(), "alpha beta  \t\nomega");
        let alpha = text.paras[0].runs.iter().find(|run| run.text == "alpha ").unwrap();
        assert_eq!(alpha.size, Some(18.));
        assert!(alpha.bold);
        let beta = text.paras[0].runs.iter().find(|run| run.text == "beta").unwrap();
        assert!(beta.bold && beta.italic && beta.underline);
        assert_eq!(beta.size, Some(12.));
        assert_eq!(beta.color, Some(0xC00000));
        assert_eq!(beta.font.as_deref(), Some("Noto Sans"));

        let group = first.shapes.iter().find(|shape| shape.kind == Kind::Group).unwrap();
        assert_eq!(group.children.len(), 1);
        assert_eq!((group.children[0].x, group.children[0].y), (720_000, 1_080_000));
        let table = first.shapes.iter().find(|shape| shape.kind == Kind::Table).unwrap();
        assert_eq!(table.table.len(), 2);
        assert_eq!(table.table[0][0].plain(), "A");
        assert_eq!(first.notes, "Speaker note");
        let image = first.shapes.iter().find(|shape| shape.kind == Kind::Picture).unwrap();
        assert_eq!(presentation.media(image.image.as_deref().unwrap()), Some(PIXEL));
        assert!(presentation.slides[1].shapes.iter().any(|shape| shape.geom == "line"));

        let pptx = presentation.save().unwrap();
        let reopened = Presentation::open(&pptx).unwrap();
        assert_eq!(reopened.slides.len(), 2);
        assert_eq!(reopened.slides[0].notes, "Speaker note");
        assert!(reopened.slides[0].shapes.iter().any(|shape| shape.text.as_ref().is_some_and(|body| body.plain() == "alpha beta  \t\nomega")));
        let image = reopened.slides[0].shapes.iter().find(|shape| shape.kind == Kind::Picture).unwrap();
        assert_eq!(reopened.media(image.image.as_deref().unwrap()), Some(PIXEL));
        assert_eq!(reopened.pkg.get(SOURCE_PART), Some(source.as_slice()));
        assert_eq!(reopened.pkg.content_type(SOURCE_PART), Some(SOURCE_CT));
    }

    /// A text colour from the box's own style is in the pptx it is saved as.
    #[test]
    fn a_graphic_styles_text_colour_is_saved() {
        let content = CONTENT.replace(r##"draw:textarea-vertical-align="middle"/></style:style>"##, r##"draw:textarea-vertical-align="middle"/><style:text-properties fo:color="#00AA55"/></style:style>"##);
        let mut p = import(&package_with(MANIFEST, &content, STYLES)).unwrap().0;
        let look = |p: &Presentation| { let t = p.slides[0].shapes.iter().find(|s| s.name == "Text frame").unwrap().text.clone().unwrap();(t.color, t.own_color.0, t.paras[0].runs.iter().take(2).map(|r| r.color).collect::<Vec<_>>()) };
        assert_eq!(look(&p), (0x00AA55, true, vec![Some(0x00AA55), Some(0xC00000)]));
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(look(&back), look(&p));
    }

    #[test]
    fn oversized_source_odp_save_fails_closed_without_losing_document_or_source() {
        let source=oversized_source();
        let (mut presentation,_)=import(&source).unwrap();
        assert_eq!(presentation.pkg.get(SOURCE_PART),Some(source.as_slice()));
        let slide_count=presentation.slides.len();
        let slide_text=first_slide_text(&presentation);

        let saved=presentation.save();
        if let Ok(bytes)=&saved {
            assert!(matches!(pureoffice_opc::ValidatedZip::new(bytes),Err(pureoffice_opc::Error::Limit {kind:pureoffice_opc::LimitKind::PartBytes,..})));
        }
        assert!(saved.is_err(),"PPTX save must reject an output the default reader cannot read");
        assert_eq!(presentation.pkg.get(SOURCE_PART),Some(source.as_slice()));
        assert_eq!(presentation.slides.len(),slide_count);
        assert_eq!(first_slide_text(&presentation),slide_text);

        let main=presentation.pkg.main_part().unwrap();
        let old_type="application/x-original-main+xml".to_string();
        presentation.pkg.content_types.overrides.insert(main.clone(),old_type.clone());
        let saved_as=presentation.save_as(pureoffice_opc::FileKind::Pptx);
        if let Ok(bytes)=&saved_as {
            assert!(matches!(pureoffice_opc::ValidatedZip::new(bytes),Err(pureoffice_opc::Error::Limit {kind:pureoffice_opc::LimitKind::PartBytes,..})));
        }
        assert!(saved_as.is_err(),"save_as must reject an output the default reader cannot read");
        assert_eq!(presentation.pkg.content_types.overrides.get(&main),Some(&old_type));
        assert_eq!(presentation.pkg.get(SOURCE_PART),Some(source.as_slice()));
        assert_eq!(presentation.slides.len(),slide_count);
        assert_eq!(first_slide_text(&presentation),slide_text);
    }

    #[test]
    fn oversized_source_odp_save_as_restores_missing_main_override() {
        let source=oversized_source();
        let (mut presentation,_)=import(&source).unwrap();
        let main=presentation.pkg.main_part().unwrap();
        presentation.pkg.content_types.overrides.remove(&main);
        assert!(!presentation.pkg.content_types.overrides.contains_key(&main));
        let saved=presentation.save_as(pureoffice_opc::FileKind::Pptx);
        if let Ok(bytes)=&saved {
            assert!(matches!(pureoffice_opc::ValidatedZip::new(bytes),Err(pureoffice_opc::Error::Limit {kind:pureoffice_opc::LimitKind::PartBytes,..})));
        }
        assert!(saved.is_err(),"save_as must reject an output the default reader cannot read");
        assert!(!presentation.pkg.content_types.overrides.contains_key(&main));
        assert_eq!(presentation.pkg.get(SOURCE_PART),Some(source.as_slice()));
    }

    #[test]
    fn rejects_encrypted_and_invalid_odp_manifests() {
        let encrypted = r##"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="content.xml"><manifest:encryption-data/></manifest:file-entry></manifest:manifest>"##;
        assert!(import(&package(encrypted)).err().unwrap().contains("encrypted"));

        let invalid = r##"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"/>"##;
        assert!(import(&package(invalid)).err().unwrap().contains("manifest entries"));

        let mut pkg = pureoffice_opc::Package::new();
        pkg.put("mimetype", ODP_MIME.as_bytes().to_vec(), None);
        pkg.put("content.xml", CONTENT.as_bytes().to_vec(), None);
        assert!(import(&pkg.write()).err().unwrap().contains("manifest"));
    }

    #[test]
    fn imports_aliased_namespaces_warns_for_rotation_and_omitted_content_and_bounds_depth() {
        let mut content = CONTENT
            .replace(
                "xmlns:presentation=\"urn:oasis:names:tc:opendocument:xmlns:presentation:1.0\"",
                "xmlns:presentation=\"urn:oasis:names:tc:opendocument:xmlns:presentation:1.0\" xmlns:animation=\"urn:oasis:names:tc:opendocument:xmlns:animation:1.0\"",
            )
            .replace(
                "draw:transform=\"translate(1cm,1cm)\"",
                "draw:transform=\"translate(1cm,1cm) rotate(1.57079632679)\"",
            )
            .replace(
                "<draw:frame draw:name=\"Text frame\"",
                "<draw:frame draw:transform=\"rotate(1.57079632679)\" draw:name=\"Text frame\"",
            )
            .replace("</draw:page>", "<animation:par/></draw:page>");
        content = alias_prefixes(&content);
        let mut styles = STYLES
            .replace(
                "<office:document-styles ",
                "<office:document-styles xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" ",
            )
            .replace(
                "<style:master-page style:name=\"Default\" style:page-layout-name=\"wide\"/>",
                "<style:master-page style:name=\"Default\" style:page-layout-name=\"wide\"><draw:rect svg:x=\"0cm\" svg:y=\"0cm\" svg:width=\"1cm\" svg:height=\"1cm\"/></style:master-page>",
            );
        styles = alias_prefixes(&styles);
        let manifest = alias_prefixes(MANIFEST);
        let (presentation, warnings) = import(&package_with(&manifest, &content, &styles)).unwrap();

        assert_eq!(presentation.size, (10_080_000, 5_670_000));
        let first = &presentation.slides[0];
        assert_eq!(first.shapes.iter().find(|s| s.name == "Text frame").unwrap().rot, 0.);
        assert_eq!(first.shapes.iter().find(|s| s.kind == Kind::Group).unwrap().rot, 0.);
        assert!(warnings.iter().filter(|w| w.contains("rotation on")).count() >= 2);
        assert!(warnings.iter().any(|w| w.contains("animations")));
        assert!(warnings.iter().any(|w| w.contains("master-page drawing objects")));

        let deep_content = format!(
            r#"<o:document-content xmlns:o="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:d="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"><o:body><o:presentation><d:page>{}<d:rect/>{}</d:page></o:presentation></o:body></o:document-content>"#,
            "<d:g>".repeat(MAX_XML_DEPTH),
            "</d:g>".repeat(MAX_XML_DEPTH),
        );
        let error = match import(&package_with(&manifest, &deep_content, &styles)) {
            Ok(_) => panic!("overdeep ODP content must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("nesting depth exceeds 256"));
    }
}
