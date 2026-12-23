//! PDF / 打印 pieces of the later 表格 features, used by
//! `export_pdf::sheet_doc` (pictures and shapes, …).

use pureoffice_core::palette::Rgba;
use pureoffice_core::pdf::{Item, PdfAlign, Span};
use pureoffice_sheet::drawings::{DrawKind, Drawing, ShapeKind, text_color};

pub(crate) fn rgba(c: u32) -> Rgba { Rgba { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8, a: 1. } }

pub(crate) fn span(text: String, size: f32, bold: bool, color: u32) -> Span {
    Span { text, font: String::new(), size, bold, italic: false, color: rgba(color), bg: None, underline: false, strike: false }
}

fn ellipse(x: f32, y: f32, w: f32, h: f32) -> Vec<(f32, f32)> {
    (0..48).map(|i| { let a = i as f32 / 48. * std::f32::consts::TAU; (x + w / 2. * (1. + a.cos()), y + h / 2. * (1. + a.sin())) }).collect()
}

fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<(f32, f32)> {
    let mut pts = vec![];
    for (cx, cy, start) in [(x + w - r, y + r, -90f32), (x + w - r, y + h - r, 0.), (x + r, y + h - r, 90.), (x + r, y + r, 180.)] {
        for i in 0..=8 { let a = (start + i as f32 * 90. / 8.).to_radians(); pts.push((cx + r * a.cos(), cy + r * a.sin())); }
    }
    pts
}

/// A picture or shape in the page rectangle (x, y, w, h); `s` is px → pt.
pub(crate) fn drawing_items(d: &Drawing, x: f32, y: f32, w: f32, h: f32, s: f32) -> Vec<Item> {
    let (fill, stroke) = (d.fill.map(rgba), d.line.map(rgba));
    let mut out = match &d.kind {
        DrawKind::Picture { data, .. } => return vec![Item::Picture { bytes: data.0.to_vec(), x, y, w, h, crop: None }],
        DrawKind::Shape(ShapeKind::Line) => {
            let Some(c) = stroke else { return vec![] };
            let (y0, y1) = if d.flip { (y + h, y) } else { (y, y + h) };
            return vec![Item::Line { x0: x, y0, x1: x + w, y1, color: c, width: 1.5 * s }];
        }
        DrawKind::Shape(ShapeKind::Rect | ShapeKind::TextBox) => vec![Item::Rect { x, y, w, h, fill, stroke }],
        DrawKind::Shape(ShapeKind::RoundRect) => vec![Item::Poly { pts: round_rect(x, y, w, h, w.min(h) * 0.16), closed: true, fill, stroke, width: s }],
        DrawKind::Shape(ShapeKind::Ellipse) => vec![Item::Poly { pts: ellipse(x, y, w, h), closed: true, fill, stroke, width: s }],
        DrawKind::Shape(ShapeKind::Arrow) => {
            let head = w.min(h) * 0.5;
            let pts = vec![(x, y + h * 0.25), (x + w - head, y + h * 0.25), (x + w - head, y), (x + w, y + h * 0.5), (x + w - head, y + h), (x + w - head, y + h * 0.75), (x, y + h * 0.75)];
            vec![Item::Poly { pts, closed: true, fill, stroke, width: s }]
        }
    };
    if !d.text.is_empty() {
        let size = 11. * s / 0.75;
        let lines: Vec<&str> = d.text.split('\n').collect();
        let tb = d.shape() == Some(ShapeKind::TextBox);
        let top = if tb { y + 2. * s } else { y + (h - lines.len() as f32 * size * 1.3).max(0.) / 2. };
        let mut text = vec![];
        for (i, line) in lines.iter().enumerate() {
            text.push(Item::Text { x: x + 4. * s, y: top + i as f32 * size * 1.3, w: (w - 8. * s).max(1.), align: if tb { PdfAlign::Left } else { PdfAlign::Center }, line: size * 1.3, spans: vec![span(line.to_string(), size, false, text_color(d.fill))] });
        }
        out.push(Item::Clip { x, y, w, h, items: text });
    }
    out
}

/// 页眉 / 页脚 of one page: header `head` pt from the top edge, footer
/// `foot` pt from the bottom, sections at the left margin, centre and right.
pub(crate) fn header_footer_items(hf: &pureoffice_sheet::printing::HeaderFooter, cx: &pureoffice_sheet::printing::HfContext, (pw, ph): (f32, f32), left: f32, right: f32, head: f32, foot: f32) -> Vec<Item> {
    let mut out = vec![];
    let w = (pw - left - right).max(1.);
    let (header, footer) = hf.on_page(cx.page);
    for (sections, y) in [(header, head), (footer, ph - foot - 12.)] {
        for (text, align) in sections.iter().zip([PdfAlign::Left, PdfAlign::Center, PdfAlign::Right]) {
            let text = pureoffice_sheet::printing::render_section(text, cx);
            if text.is_empty() { continue }
            out.push(Item::Text { x: left, y, w, align, line: 12., spans: vec![span(text, 9., false, 0x202020)] });
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use pureoffice_core::pdf::Item;
    use pureoffice_sheet::Workbook;
    use pureoffice_sheet::drawings::ShapeKind;

    pub(crate) fn walk<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
        for item in items {
            out.push(item);
            match item { Item::Clip { items, .. } | Item::Transform { items, .. } | Item::Opacity { items, .. } => walk(items, out), _ => {} }
        }
    }

    #[test]
    fn pictures_and_shapes_print() {
        let mut w = Workbook::new("print");
        w.fill(0, &[vec!["x".into()]]).unwrap();
        w.select((2, 2), (2, 2));
        let i = w.add_shape(0, ShapeKind::Ellipse).unwrap();
        w.x.drawings[i].text = "形状文字".into();
        w.add_shape(0, ShapeKind::Line).unwrap();
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        w.add_picture(0, png.into_inner(), "png", (4., 4.)).unwrap();
        let doc = crate::export_pdf::sheet_doc(&w);
        let mut all = vec![];
        walk(&doc.pages[0].items, &mut all);
        assert!(all.iter().any(|i| matches!(i, Item::Poly { pts, closed: true, .. } if pts.len() == 48)));
        assert!(all.iter().any(|i| matches!(i, Item::Line { .. })));
        assert!(all.iter().any(|i| matches!(i, Item::Picture { .. })));
        let pdf = pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();
        assert!(pdf.text(0).contains("形状文字"));
    }

    #[test]
    fn print_area_titles_header_footer_and_breaks_reach_the_pdf() {
        let mut w = Workbook::new("report");
        let mut rows: Vec<Vec<String>> = vec![vec!["Head".into(), "Value".into(), "outside".into()]];
        rows.extend((2..=100).map(|r| vec![format!("r{r}"), r.to_string(), "outside".into()]));
        w.fill(0, &rows).unwrap();
        w.set_print_area(0, Some((1, 1, 100, 2))).unwrap();
        w.set_print_titles(0, Some((1, 1)), None).unwrap();
        w.set_header_footer(0, [String::new(), "&A 报表".into(), String::new()], [String::new(), "第 &P 页 / 共 &N 页".into(), String::new()]);
        w.insert_page_break(0, 30, 1);
        let doc = crate::export_pdf::sheet_doc(&w);
        // Rows 1–29 (break at 30), 30–67 under the repeated title, 68–100.
        assert_eq!(doc.pages.len(), 3);
        let text = |items: &[Item]| { let mut all = vec![]; walk(items, &mut all); all.iter().filter_map(|i| if let Item::Text { spans, .. } = i { Some(spans.iter().map(|s| s.text.clone()).collect::<String>()) } else { None }).collect::<Vec<_>>() };
        let second = text(&doc.pages[1].items);
        assert!(second.contains(&"Head".to_string()) && second.contains(&"r30".to_string()), "{second:?}");
        assert!(!second.iter().any(|t| t == "outside"));
        assert!(second.contains(&"第 2 页 / 共 3 页".to_string()) && second.contains(&"Sheet1 报表".to_string()));
        let pdf = pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();
        assert!(pdf.text(2).contains("第 3 页 / 共 3 页"));
        // A file whose first and even pages have their own; the even footer is blank.
        let mut pkg = pureoffice_opc::Package::read(&w.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();
        let xml = pkg.text("xl/worksheets/sheet1.xml").unwrap();
        let (a, b) = (xml.find("<headerFooter>").unwrap(), xml.find("</headerFooter>").unwrap());
        let xml = format!("{}<headerFooter differentFirst=\"1\" differentOddEven=\"1\">{}<evenHeader>&amp;C偶数页</evenHeader><firstHeader>&amp;C封面</firstHeader><firstFooter>&amp;R首页脚</firstFooter>{}", &xml[..a], &xml[a + "<headerFooter>".len()..b], &xml[b..]);
        pkg.put("xl/worksheets/sheet1.xml", xml, None);
        let own = Workbook::open(&pkg.write(), pureoffice_opc::FileKind::Xlsx, "report").unwrap();
        let doc = crate::export_pdf::sheet_doc(&own);
        let marks = ["封面", "首页脚", "偶数页", "Sheet1 报表", "第 1 页 / 共 3 页", "第 2 页 / 共 3 页", "第 3 页 / 共 3 页"];
        let found: Vec<Vec<String>> = doc.pages.iter().map(|p| text(&p.items).into_iter().filter(|t| marks.contains(&t.as_str())).collect()).collect();
        assert_eq!(found, [vec!["封面", "首页脚"], vec!["偶数页"], vec!["Sheet1 报表", "第 3 页 / 共 3 页"]]);
        // The area's blank rows print too.
        w.set_print_area(0, Some((1, 1, 200, 2))).unwrap();
        let doc = crate::export_pdf::sheet_doc(&w);
        assert_eq!(doc.pages.len(), 6);
        assert!(text(&doc.pages[5].items).contains(&"第 6 页 / 共 6 页".to_string()));
    }
}
