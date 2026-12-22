//! 插入 › 图片 / 形状: floating pictures and a few preset shapes (矩形, 圆角
//! 矩形, 椭圆, 箭头, 直线, 文本框) in a sheet's drawing part, next to its
//! charts (`xdr:pic` / `xdr:sp` / `xdr:cxnSp` under the same anchors the
//! charts use). A drawing read from the file remembers its anchor XML: saved
//! unchanged it is left alone, moved it only gets new markers, otherwise it
//! is rewritten. Anchors this module does not recognise are never touched.

use crate::charts::{self, A, ChartAnchor, ChartMarker, ChartRect, R, XDR};
use crate::{Error, Workbook};
use pureoffice_opc::xml::{Node, esc, parse};
use pureoffice_opc::{Package, REL, Rel, next_rel_id};
use std::collections::HashSet;
use std::sync::Arc;

const EMU: f64 = 9525.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind { Rect, RoundRect, Ellipse, Arrow, Line, TextBox }

impl ShapeKind {
    pub const ALL: [ShapeKind; 6] = [ShapeKind::Rect, ShapeKind::RoundRect, ShapeKind::Ellipse, ShapeKind::Arrow, ShapeKind::Line, ShapeKind::TextBox];
    fn prst(self) -> &'static str {
        match self { ShapeKind::Rect | ShapeKind::TextBox => "rect", ShapeKind::RoundRect => "roundRect", ShapeKind::Ellipse => "ellipse", ShapeKind::Arrow => "rightArrow", ShapeKind::Line => "line" }
    }
    pub fn label(self) -> (&'static str, &'static str) {
        match self { ShapeKind::Rect => ("矩形", "Rectangle"), ShapeKind::RoundRect => ("圆角矩形", "Rounded rectangle"), ShapeKind::Ellipse => ("椭圆", "Oval"), ShapeKind::Arrow => ("箭头", "Arrow"), ShapeKind::Line => ("直线", "Line"), ShapeKind::TextBox => ("文本框", "Text box") }
    }
    /// Default fill / outline: the default theme's accent 1 and its 50% shade;
    /// a text box is white with a grey outline.
    fn colors(self) -> (Option<u32>, Option<u32>) {
        match self { ShapeKind::TextBox => (Some(0xFFFFFF), Some(0xBFBFBF)), ShapeKind::Line => (None, Some(0x4472C4)), _ => (Some(0x4472C4), Some(0x2F528F)) }
    }
}

/// Picture bytes, shared by undo snapshots (Debug prints the length only).
#[derive(Clone, PartialEq)]
pub struct Blob(pub Arc<Vec<u8>>);
impl std::fmt::Debug for Blob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Blob({})", self.0.len()) }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawKind {
    /// Image bytes and their file extension (png, jpeg, gif, bmp).
    Picture { data: Blob, ext: String },
    Shape(ShapeKind),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub sheet: String,
    pub kind: DrawKind,
    pub anchor: ChartAnchor,
    pub name: String,
    pub text: String,
    /// Fill and outline RGB; `None` is no fill / no line.
    pub fill: Option<u32>,
    pub line: Option<u32>,
    /// A line from bottom-left to top-right (`flipV`).
    pub flip: bool,
    pub(crate) origin: Option<Origin>,
}

/// Where a drawing was read from: its drawing part, `cNvPr` id, the anchor
/// XML and the drawing as parsed (to tell what changed).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Origin { part: String, id: u32, base: Box<Drawing> }

impl Drawing {
    pub fn is_picture(&self) -> bool { matches!(self.kind, DrawKind::Picture { .. }) }
    pub fn shape(&self) -> Option<ShapeKind> { if let DrawKind::Shape(k) = self.kind { Some(k) } else { None } }
    fn bare(&self) -> Drawing { Drawing { origin: None, ..self.clone() } }
}

fn rgb(node: &Node) -> Option<u32> {
    if let Some(c) = node.child("srgbClr") { return u32::from_str_radix(c.attr("val")?, 16).ok() }
    let c = node.child("schemeClr")?;
    // The default theme's colours; files with other themes come out close.
    Some(match c.attr("val")? { "accent1" | "tx2" => 0x4472C4, "accent2" => 0xED7D31, "accent3" => 0xA5A5A5, "accent4" => 0xFFC000, "accent5" => 0x5B9BD5, "accent6" => 0x70AD47, "lt1" | "bg1" => 0xFFFFFF, "dk1" | "tx1" => 0x000000, "lt2" | "bg2" => 0xE7E6E6, "dk2" => 0x44546A, _ => return None })
}

/// The fill and outline a `spPr` asks for, falling back to the shape style.
fn paint(sp: &Node, defaults: (Option<u32>, Option<u32>)) -> (Option<u32>, Option<u32>) {
    let pr = sp.child("spPr");
    let style = sp.child("style");
    let fill = match pr {
        Some(p) if p.child("noFill").is_some() => None,
        Some(p) if p.child("solidFill").is_some() => p.child("solidFill").and_then(rgb).or(defaults.0),
        _ => style.and_then(|s| s.child("fillRef")).and_then(rgb).or(defaults.0),
    };
    let line = match pr.and_then(|p| p.child("ln")) {
        Some(l) if l.child("noFill").is_some() => None,
        Some(l) if l.child("solidFill").is_some() => l.child("solidFill").and_then(rgb).or(defaults.1),
        _ => style.and_then(|s| s.child("lnRef")).and_then(rgb).or(defaults.1),
    };
    (fill, line)
}

fn body_text(sp: &Node) -> String {
    let Some(body) = sp.child("txBody") else { return String::new() };
    body.children.iter().filter(|p| p.name == "p").map(|p| p.children.iter().filter(|r| matches!(r.name.as_str(), "r" | "fld")).filter_map(|r| r.child("t")).map(|t| t.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

/// The drawing an anchor holds, when it is one this module models.
fn recognize(anchor: &Node, sheet: &str, part: &str, pkg: &Package, rels: &[Rel]) -> Option<Drawing> {
    let geometry = charts::parse_anchor(anchor)?;
    let obj = anchor.children.iter().find(|n| matches!(n.name.as_str(), "pic" | "sp" | "cxnSp"))?;
    let nv = obj.children.iter().find(|n| n.name.starts_with("nv"))?;
    let cnv = nv.child("cNvPr")?;
    let id: u32 = cnv.attr("id")?.parse().ok()?;
    let name = cnv.attr("name").unwrap_or_default().to_string();
    let flip = obj.child("spPr").and_then(|p| p.child("xfrm")).and_then(|x| x.attr("flipV")).is_some_and(|v| v == "1" || v == "true");
    let mut d = match obj.name.as_str() {
        "pic" => {
            let embed = obj.child("blipFill")?.child("blip")?.attr("embed")?;
            let rel = rels.iter().find(|r| r.id == embed && !r.external)?;
            let data = pkg.get(&rel.target)?.to_vec();
            let ext = rel.target.rsplit('.').next().unwrap_or("png").to_ascii_lowercase();
            if !matches!(ext.as_str(), "png" | "jpeg" | "jpg" | "gif" | "bmp") { return None }
            Drawing { sheet: sheet.into(), kind: DrawKind::Picture { data: Blob(Arc::new(data)), ext }, anchor: geometry, name, text: String::new(), fill: None, line: None, flip: false, origin: None }
        }
        _ => {
            let prst = obj.child("spPr")?.child("prstGeom")?.attr("prst")?;
            let txbox = nv.child("cNvSpPr").and_then(|c| c.attr("txBox")).is_some_and(|v| v == "1" || v == "true");
            let kind = match prst {
                "rect" if txbox => ShapeKind::TextBox,
                "rect" => ShapeKind::Rect,
                "roundRect" => ShapeKind::RoundRect,
                "ellipse" => ShapeKind::Ellipse,
                "rightArrow" => ShapeKind::Arrow,
                "line" | "straightConnector1" => ShapeKind::Line,
                _ => return None,
            };
            // Only plain text bodies: rich runs would be flattened on rewrite.
            let (fill, line) = paint(obj, kind.colors());
            Drawing { sheet: sheet.into(), kind: DrawKind::Shape(kind), anchor: geometry, name, text: body_text(obj), fill, line, flip, origin: None }
        }
    };
    d.origin = Some(Origin { part: part.into(), id, base: Box::new(d.bare()) });
    Some(d)
}

/// Where a shape anchor's text body is in the part's XML.
fn obj_body(anchor: &Node) -> Option<(usize, usize)> {
    anchor.children.iter().find(|n| n.name == "sp")?.child("txBody").map(|b| b.span)
}

fn anchors(root: &Node) -> impl Iterator<Item = &Node> {
    root.children.iter().filter(|a| matches!(a.name.as_str(), "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor"))
}

pub(crate) fn read(pkg: &Package) -> Vec<Drawing> {
    let Some(main) = pkg.main_part() else { return vec![] };
    let mut out = vec![];
    for (name, sheet) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(part) = charts::drawing(pkg, &sheet) else { continue };
        let Some(root) = pkg.text(&part).and_then(|x| parse(&x)) else { continue };
        let rels = pkg.rels(&part);
        out.extend(anchors(&root).filter_map(|a| recognize(a, &name, &part, pkg, &rels)));
    }
    out
}

fn mime(ext: &str) -> &'static str {
    match ext { "jpeg" | "jpg" => "image/jpeg", "gif" => "image/gif", "bmp" => "image/bmp", _ => "image/png" }
}

fn color_xml(c: u32) -> String { format!("<a:solidFill><a:srgbClr val=\"{c:06X}\"/></a:solidFill>") }

/// Black text on light fills (and no fill), white on dark ones.
pub fn text_color(fill: Option<u32>) -> u32 {
    let Some(c) = fill else { return 0 };
    let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
    if r * 299 + g * 587 + b * 114 > 150_000 { 0 } else { 0xFFFFFF }
}

/// A fresh anchor for `d` (cNvPr `id`; `embed` is a picture's image rel);
/// `body` is a shape's text body kept as read.
fn anchor_xml(d: &Drawing, id: u32, embed: &str, rect: Option<ChartRect>, body: Option<&str>) -> String {
    let (tag, position) = match d.anchor {
        ChartAnchor::TwoCell { from, to } => ("twoCellAnchor", format!("{}{}", charts::marker_xml("from", from), charts::marker_xml("to", to))),
        ChartAnchor::OneCell { from, width, height } => ("oneCellAnchor", format!("{}<xdr:ext cx=\"{width}\" cy=\"{height}\"/>", charts::marker_xml("from", from))),
        ChartAnchor::Absolute { x, y, width, height } => ("absoluteAnchor", format!("<xdr:pos x=\"{x}\" y=\"{y}\"/><xdr:ext cx=\"{width}\" cy=\"{height}\"/>")),
    };
    let edit = if d.is_picture() && tag == "twoCellAnchor" { " editAs=\"oneCell\"" } else { "" };
    let r = rect.unwrap_or(ChartRect { x: 0., y: 0., width: 0., height: 0. });
    let e = |v: f64| (v * EMU).round().max(0.) as i64;
    let flip = if d.flip { " flipV=\"1\"" } else { "" };
    let xfrm = format!("<a:xfrm{flip}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>", e(r.x), e(r.y), e(r.width), e(r.height));
    let name = esc(&d.name);
    let body = match &d.kind {
        DrawKind::Picture { .. } => format!(r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="{name}"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="{embed}"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr>{xfrm}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>"#),
        DrawKind::Shape(kind) => {
            let fill = d.fill.map_or("<a:noFill/>".to_string(), color_xml);
            let line = d.line.map_or("<a:ln><a:noFill/></a:ln>".to_string(), |c| format!("<a:ln w=\"12700\">{}</a:ln>", color_xml(c)));
            let txbox = if *kind == ShapeKind::TextBox { " txBox=\"1\"" } else { "" };
            let algn = if *kind == ShapeKind::TextBox { "l" } else { "ctr" };
            let ink = text_color(d.fill);
            let paras: String = if d.text.is_empty() { format!("<a:p><a:pPr algn=\"{algn}\"/><a:endParaRPr lang=\"zh-CN\" sz=\"1100\"/></a:p>") } else {
                d.text.split('\n').map(|t| format!("<a:p><a:pPr algn=\"{algn}\"/><a:r><a:rPr lang=\"zh-CN\" sz=\"1100\">{}</a:rPr><a:t>{}</a:t></a:r></a:p>", color_xml(ink), esc(t))).collect()
            };
            let anchor = if *kind == ShapeKind::TextBox { "t" } else { "ctr" };
            let text = if *kind == ShapeKind::Line { String::new() } else if let Some(body) = body { body.to_string() } else { format!(r#"<xdr:txBody><a:bodyPr vertOverflow="clip" horzOverflow="clip" wrap="square" rtlCol="0" anchor="{anchor}"/><a:lstStyle/>{paras}</xdr:txBody>"#) };
            format!(r#"<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="{name}"/><xdr:cNvSpPr{txbox}/></xdr:nvSpPr><xdr:spPr>{xfrm}<a:prstGeom prst="{}"><a:avLst/></a:prstGeom>{fill}{line}</xdr:spPr>{text}</xdr:sp>"#, kind.prst())
        }
    };
    format!(r#"<xdr:{tag} xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:r="{R}"{edit}>{position}{body}<xdr:clientData/></xdr:{tag}>"#)
}

pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, sheet) in crate::preserve::sheet_parts(pkg, &main) {
        let wanted: Vec<&Drawing> = wb.x.drawings.iter().filter(|d| d.sheet == name).collect();
        let draw = match charts::drawing(pkg, &sheet) {
            Some(p) => p,
            None if wanted.is_empty() => continue,
            // A <drawing> whose part can't be resolved: leave the sheet alone.
            None if pkg.text(&sheet).and_then(|x| parse(&x)).is_some_and(|root| root.children.iter().any(|n| n.name == "drawing")) => continue,
            None => charts::ensure_drawing(pkg, &sheet),
        };
        let Some(mut xml) = pkg.text(&draw) else { continue };
        let Some(root) = parse(&xml) else { continue };
        let mut rels = pkg.rels(&draw);
        let mut edits = vec![];
        let mut kept = HashSet::new();
        let sheet_index = wb.sheet_names().iter().position(|n| *n == name).map(|i| i as u32);
        for a in anchors(&root) {
            let Some(found) = recognize(a, &name, &draw, pkg, &rels) else { continue };
            let Some(origin) = found.origin else { continue };
            let Some(d) = wanted.iter().find(|d| d.origin.as_ref().is_some_and(|o| o.part == origin.part && o.id == origin.id)) else {
                edits.push((a.span, String::new()));
                continue;
            };
            kept.insert(origin.id);
            let o = d.origin.as_ref().expect("origin");
            let now = d.bare();
            if now == *o.base { continue }
            if (Drawing { anchor: o.base.anchor, ..now.clone() }) == *o.base && let Some(updated) = charts::updated_anchor(&xml, a, d.anchor) {
                edits.push((a.span, updated));
                continue;
            }
            let embed = a.find("blip").and_then(|b| b.attr("embed")).unwrap_or_default().to_string();
            let embed = if matches!((&now.kind, &o.base.kind), (DrawKind::Picture { data: x, .. }, DrawKind::Picture { data: y, .. }) if x == y) { embed } else { add_image(pkg, &mut rels, &draw, &now) };
            // Text not edited: its body stays as read (runs, sizes, colours), only
            // the shape's own properties are rewritten.
            let body = obj_body(a).filter(|_| now.text == o.base.text).map(|(s, e)| xml[s..e].to_string());
            edits.push((a.span, anchor_xml(&now, o.id, &embed, sheet_index.and_then(|s| wb.anchor_rect(s, d.anchor)), body.as_deref())));
        }
        edits.sort_by_key(|(span, _)| span.0);
        for ((start, end), rep) in edits.into_iter().rev() { xml.replace_range(start..end, &rep); }
        let mut id = parse(&xml).map(|r| charts::max_id(&r)).unwrap_or(0);
        for d in wanted.iter().filter(|d| !d.origin.as_ref().is_some_and(|o| o.part == draw && kept.contains(&o.id))) {
            id += 1;
            let embed = if d.is_picture() { add_image(pkg, &mut rels, &draw, d) } else { String::new() };
            xml = charts::append(&xml, &anchor_xml(d, id, &embed, sheet_index.and_then(|s| wb.anchor_rect(s, d.anchor)), None));
        }
        // Image relationships no anchor uses any more.
        rels.retain(|r| !r.kind.ends_with("/image") || xml.contains(&format!("\"{}\"", r.id)));
        pkg.put(&draw, xml, None);
        pkg.set_rels(&draw, &rels);
    }
}

fn add_image(pkg: &mut Package, rels: &mut Vec<Rel>, draw: &str, d: &Drawing) -> String {
    let DrawKind::Picture { data, ext } = &d.kind else { return String::new() };
    let ext = if ext == "jpg" { "jpeg" } else { ext.as_str() };
    let part = pkg.free_name("xl/media", "image", ext);
    pkg.put(&part, data.0.as_slice(), None);
    pkg.default_type(ext, mime(ext));
    let id = next_rel_id(rels);
    rels.push(Rel { id: id.clone(), kind: format!("{REL}/image"), target: part, external: false });
    let _ = draw;
    id
}

impl Workbook {
    /// An anchor's rectangle in unzoomed sheet pixels (a line may be flat).
    pub fn anchor_rect(&self, sheet: u32, anchor: ChartAnchor) -> Option<ChartRect> {
        let px = |v: i64| v as f64 / EMU;
        let r = match anchor {
            ChartAnchor::Absolute { x, y, width, height } => ChartRect { x: px(x), y: px(y), width: px(width), height: px(height) },
            ChartAnchor::OneCell { from, width, height } => { let (x, y) = self.marker_position(sheet, from)?; ChartRect { x, y, width: px(width), height: px(height) } }
            ChartAnchor::TwoCell { from, to } => { let (x, y) = self.marker_position(sheet, from)?; let (r, b) = self.marker_position(sheet, to)?; ChartRect { x, y, width: r - x, height: b - y } }
        };
        (r.x.is_finite() && r.y.is_finite() && r.width >= 0. && r.height >= 0.).then_some(r)
    }

    /// `rect` as an anchor of the same kind as `like`.
    pub fn rect_anchor(&self, sheet: u32, like: ChartAnchor, rect: ChartRect) -> Option<ChartAnchor> {
        let (x, y, w, h) = (rect.x.max(0.), rect.y.max(0.), rect.width.max(0.), rect.height.max(0.));
        if !(x + w).is_finite() || !(y + h).is_finite() || x + w > self.axis_extent(sheet, true)? || y + h > self.axis_extent(sheet, false)? { return None }
        Some(match like {
            ChartAnchor::Absolute { .. } => ChartAnchor::Absolute { x: charts::to_emu(x)?, y: charts::to_emu(y)?, width: charts::to_emu(w)?, height: charts::to_emu(h)? },
            ChartAnchor::OneCell { .. } => ChartAnchor::OneCell { from: self.marker_at(sheet, x, y)?, width: charts::to_emu(w)?.max(1), height: charts::to_emu(h)?.max(1) },
            ChartAnchor::TwoCell { .. } => ChartAnchor::TwoCell { from: self.marker_at(sheet, x, y)?, to: self.marker_at(sheet, x + w, y + h)? },
        })
    }

    fn sheet_of(&self, name: &str) -> Option<u32> { self.sheet_names().iter().position(|n| n == name).map(|i| i as u32) }

    pub fn drawing_rect(&self, d: &Drawing) -> Option<ChartRect> { self.anchor_rect(self.sheet_of(&d.sheet)?, d.anchor) }

    pub fn set_drawing_rect(&mut self, index: usize, rect: ChartRect) -> Result<(), Error> {
        let d = self.x.drawings.get(index).ok_or_else(|| Error::Corrupt("Drawing was not found".into()))?;
        let sheet = self.sheet_of(&d.sheet).ok_or_else(|| Error::Corrupt("Drawing worksheet was not found".into()))?;
        let anchor = self.rect_anchor(sheet, d.anchor, rect).ok_or_else(|| Error::Corrupt("Drawing is outside the worksheet".into()))?;
        self.x.drawings[index].anchor = anchor;
        Ok(())
    }

    fn new_anchor(&self, sheet: u32, w: f64, h: f64) -> Option<ChartAnchor> {
        let (_, r, c) = self.model.get_selected_cell();
        let (x, y) = self.cell_origin(sheet, r, c)?;
        self.rect_anchor(sheet, ChartAnchor::TwoCell { from: ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 }, to: ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 } }, ChartRect { x, y, width: w, height: h })
    }

    fn next_name(&self, stem: &str) -> String {
        let n = (1..).find(|i| !self.x.drawings.iter().any(|d| d.name == format!("{stem} {i}"))).unwrap_or(1);
        format!("{stem} {n}")
    }

    /// 插入 › 图片 at the active cell; `size` is the image's pixel size,
    /// scaled down to fit 480×360.
    pub fn add_picture(&mut self, sheet: u32, data: Vec<u8>, ext: &str, size: (f64, f64)) -> Option<usize> {
        let name = self.sheet_name(sheet)?;
        let k = (480. / size.0.max(1.)).min(360. / size.1.max(1.)).min(1.);
        let anchor = self.new_anchor(sheet, (size.0 * k).max(8.), (size.1 * k).max(8.))?;
        let ext = ext.to_ascii_lowercase();
        let d = Drawing { sheet: name, kind: DrawKind::Picture { data: Blob(Arc::new(data)), ext }, anchor, name: self.next_name("Picture"), text: String::new(), fill: None, line: None, flip: false, origin: None };
        self.x.drawings.push(d);
        Some(self.x.drawings.len() - 1)
    }

    /// 插入 › 形状 / 文本框 at the active cell.
    pub fn add_shape(&mut self, sheet: u32, kind: ShapeKind) -> Option<usize> {
        let name = self.sheet_name(sheet)?;
        let (w, h) = match kind { ShapeKind::Line => (160., 0.), ShapeKind::TextBox => (180., 60.), _ => (160., 100.) };
        let anchor = self.new_anchor(sheet, w, h)?;
        let (fill, line) = kind.colors();
        let stem = match kind { ShapeKind::TextBox => "TextBox", ShapeKind::Line => "Straight Connector", _ => "Shape" };
        self.x.drawings.push(Drawing { sheet: name, kind: DrawKind::Shape(kind), anchor, name: self.next_name(stem), text: String::new(), fill, line, flip: false, origin: None });
        Some(self.x.drawings.len() - 1)
    }

    pub fn remove_drawing(&mut self, index: usize) -> bool {
        if index >= self.x.drawings.len() { return false }
        self.x.drawings.remove(index);
        true
    }

    /// Rows/columns inserted (`n` > 0) or deleted (`n` < 0) at 1-based `at`:
    /// cell-anchored drawings move with their cells.
    pub(crate) fn drawings_shift(&mut self, sheet: &str, rows: bool, at: i32, n: i32) {
        let shift = |m: &mut ChartMarker| {
            let v = if rows { &mut m.row } else { &mut m.col };
            let i = *v as i32 + 1;
            if n > 0 && i >= at { *v = (*v as i32 + n) as u32 }
            else if n < 0 && i >= at { *v = (i + n).max(at).saturating_sub(1).max(0) as u32 }
        };
        // 切片器 panels move with the cells like pictures.
        let slicers = self.x.slicers.iter_mut().filter(|s| s.sheet == sheet).map(|s| &mut s.anchor);
        for a in self.x.drawings.iter_mut().filter(|d| d.sheet == sheet).map(|d| &mut d.anchor).chain(slicers) {
            match a {
                ChartAnchor::TwoCell { from, to } => { shift(from); shift(to); }
                ChartAnchor::OneCell { from, .. } => shift(from),
                ChartAnchor::Absolute { .. } => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    /// A 2×1 PNG.
    fn png() -> Vec<u8> {
        vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0xF4, 0x22, 0x7F, 0x8A, 0, 0, 0, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x56, 0xC7, 0x2F, 0x0D, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82]
    }

    fn reopen(w: &Workbook) -> Workbook { Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "x").unwrap() }

    #[test]
    fn pictures_and_shapes_round_trip_through_xlsx() {
        let mut w = Workbook::new("draw");
        w.fill(0, &[vec!["a".into()]]).unwrap();
        w.select((2, 2), (2, 2));
        let p = w.add_picture(0, png(), "png", (200., 100.)).unwrap();
        for kind in ShapeKind::ALL { w.select((4, 3), (4, 3)); w.add_shape(0, kind).unwrap(); }
        w.x.drawings[2].text = "第一行\n<second>".into();
        w.x.drawings[3].fill = Some(0xFF0000);
        w.x.drawings[4].line = None;
        w.x.drawings[5].flip = true;
        let r = w.drawing_rect(&w.x.drawings[p]).unwrap();
        assert_eq!((r.x, r.y, r.width, r.height), (90., 25., 200., 100.));
        let back = reopen(&w);
        assert_eq!(back.x.drawings.len(), 7);
        for (a, b) in w.x.drawings.iter().zip(&back.x.drawings) { assert_eq!(a.bare(), Drawing { origin: None, ..b.clone() }); }
        // Saved again unchanged, the drawing part is byte-identical.
        let pkg = |w: &Workbook| Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let (one, two) = (pkg(&back), pkg(&reopen(&back)));
        assert_eq!(one.text("xl/drawings/drawing1.xml"), two.text("xl/drawings/drawing1.xml"));
    }

    #[test]
    fn edits_keep_foreign_anchors_and_charts() {
        let mut w = Workbook::new("draw");
        w.fill(0, &[vec!["k".into(), "v".into()], vec!["a".into(), "1".into()], vec!["b".into(), "2".into()]]).unwrap();
        let chart = w.chart_from_range(0, (1, 1, 3, 2), pureoffice_opc::chart::ChartKind::Column).unwrap();
        w.add_chart(0, chart, Some((1, 1, 3, 2)));
        w.add_shape(0, ShapeKind::Rect).unwrap();
        w.add_shape(0, ShapeKind::Ellipse).unwrap();
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        // A foreign group shape next to ours.
        let part = "xl/drawings/drawing1.xml";
        let xml = pkg.text(part).unwrap();
        let foreign = format!(r#"<xdr:absoluteAnchor xmlns:xdr="{XDR}" xmlns:a="{A}"><xdr:pos x="0" y="0"/><xdr:ext cx="10" cy="10"/><xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="99" name="Group"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr/></xdr:grpSp><xdr:clientData/></xdr:absoluteAnchor>"#);
        pkg.put(part, charts::append(&xml, &foreign), None);
        let mut w = Workbook::open(&pkg.write(), FileKind::Xlsx, "x").unwrap();
        assert_eq!(w.x.drawings.len(), 2);
        // Move the rectangle, recolour nothing, delete the oval.
        let r = w.drawing_rect(&w.x.drawings[0]).unwrap();
        w.set_drawing_rect(0, ChartRect { x: r.x + 200., ..r }).unwrap();
        w.remove_drawing(1);
        let saved = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let xml = saved.text(part).unwrap();
        assert!(xml.contains("name=\"Group\"") && xml.contains("c:chart ") && !xml.contains("ellipse"));
        let back = Workbook::open(&saved.write(), FileKind::Xlsx, "x").unwrap();
        assert_eq!(back.x.drawings.len(), 1);
        assert_eq!(back.drawing_rect(&back.x.drawings[0]).unwrap().x, r.x + 200.);
        assert_eq!(back.charts.len(), 1);
    }

    #[test]
    fn recolouring_keeps_an_imported_text_body() {
        let mut w = Workbook::new("draw");
        w.add_shape(0, ShapeKind::TextBox).unwrap();
        w.x.drawings[0].text = "plain".into();
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        // Rich runs another application wrote: bold, a size and a colour.
        let part = "xl/drawings/drawing1.xml";
        let xml = pkg.text(part).unwrap();
        let start = xml.find("<xdr:txBody>").unwrap();
        let end = xml.find("</xdr:txBody>").unwrap() + "</xdr:txBody>".len();
        let rich = r#"<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr algn="r"/><a:r><a:rPr lang="en-US" sz="1800" b="1"><a:solidFill><a:srgbClr val="C00000"/></a:solidFill></a:rPr><a:t>Bold</a:t></a:r><a:r><a:rPr lang="en-US" sz="900"/><a:t> small</a:t></a:r></a:p></xdr:txBody>"#;
        pkg.put(part, format!("{}{rich}{}", &xml[..start], &xml[end..]), None);
        let mut w = Workbook::open(&pkg.write(), FileKind::Xlsx, "x").unwrap();
        assert_eq!(w.x.drawings[0].text, "Bold small");
        w.x.drawings[0].fill = Some(0x00B050);
        let saved = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let xml = saved.text(part).unwrap();
        assert!(xml.contains(rich), "{xml}");
        assert!(xml.contains("00B050"), "{xml}");
        // Editing the text itself writes the new text.
        let mut w = Workbook::open(&saved.write(), FileKind::Xlsx, "x").unwrap();
        w.x.drawings[0].text = "new".into();
        let xml = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap().text(part).unwrap();
        assert!(xml.contains("<a:t>new</a:t>") && !xml.contains("Bold"), "{xml}");
    }

    #[test]
    fn rows_inserted_above_move_drawings() {
        let mut w = Workbook::new("draw");
        w.select((5, 2), (5, 2));
        w.add_shape(0, ShapeKind::Rect).unwrap();
        w.drawings_shift("Sheet1", true, 2, 3);
        let ChartAnchor::TwoCell { from, .. } = w.x.drawings[0].anchor else { panic!() };
        assert_eq!((from.row, from.col), (7, 1));
        w.drawings_shift("Sheet1", false, 1, -1);
        let ChartAnchor::TwoCell { from, .. } = w.x.drawings[0].anchor else { panic!() };
        assert_eq!(from.col, 0);
    }
}
