//! 导出为 PDF for the spreadsheet and presentation components: each turns
//! its model into the same paint ops the writer uses (`pureoffice_core::pdf`),
//! rendered by Quartz on macOS and krilla elsewhere.

use gpui::*;
use pureoffice_core::palette::Rgba;
use pureoffice_core::pdf::{Item, PagePaint, PdfAlign, PdfDoc, Span};
use pureoffice_sheet::Workbook;
use pureoffice_slides::{Align, Anchor, EMU_PER_PT, Kind, Presentation};

fn rgba(c: u32) -> Rgba {
    Rgba { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8, a: 1. }
}

const INK: u32 = 0x202020;

fn span(text: String, size: f32, bold: bool, italic: bool, underline: bool, color: u32) -> Span {
    Span { text, font: String::new(), size, bold, italic, color: rgba(color), bg: None, underline, strike: false }
}

/// Break `text` into lines no wider than `w` (approximate advances: CJK a
/// full em, other characters about half).
fn wrap(text: &str, size: f32, w: f32) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    let mut cw = 0.;
    for ch in text.chars() {
        let adv = if (ch as u32) < 0x2E80 { size * 0.55 } else { size };
        if cw + adv > w && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cw = 0.;
        }
        cur.push(ch);
        cw += adv;
    }
    lines.push(cur);
    lines
}

/// Every slide as one page the slide's size.
pub fn slides_doc(p: &Presentation) -> PdfDoc {
    let pt = |e: i64| e as f32 / EMU_PER_PT as f32;
    let (w, h) = (pt(p.size.0), pt(p.size.1));
    let pages = (0..p.slides.len())
        .map(|i| {
            let mut items = vec![Item::Rect { x: 0., y: 0., w, h, fill: Some(rgba(p.background(i))), stroke: None }];
            let mut shapes: Vec<&pureoffice_slides::Shape> = vec![];
            for s in &p.slides[i].shapes {
                if s.kind == Kind::Group { shapes.extend(s.children.iter()) } else { shapes.push(s) }
            }
            for s in shapes {
                let (x, y, sw, sh) = (pt(s.x), pt(s.y), pt(s.w), pt(s.h));
                match s.kind {
                    Kind::Picture => {
                        if let Some(b) = s.image.as_deref().and_then(|part| p.media(part)) {
                            items.push(Item::Image { bytes: b.to_vec(), x, y, w: sw, h: sh, crop: None });
                        }
                        continue;
                    }
                    Kind::Table => {
                        let rows = s.table.len().max(1) as f32;
                        for (ri, row) in s.table.iter().enumerate() {
                            let cols = row.len().max(1) as f32;
                            for (ci, cell) in row.iter().enumerate() {
                                let (cx, cy, cw, ch) = (x + sw / cols * ci as f32, y + sh / rows * ri as f32, sw / cols, sh / rows);
                                items.push(Item::Rect { x: cx, y: cy, w: cw, h: ch, fill: (ri == 0).then(|| rgba(0xDCE6F5)), stroke: Some(rgba(0x9E9E9E)) });
                                items.push(Item::Text { x: cx + 4., y: cy, w: cw - 8., align: PdfAlign::Left, line: ch, spans: vec![span(cell.plain(), 12., ri == 0, false, false, INK)] });
                            }
                        }
                        continue;
                    }
                    _ => {}
                }
                let boxy = s.geom == "rect" || s.geom == "custom";
                let outline = (!boxy || s.rot != 0. || s.flip_h || s.flip_v).then(|| pureoffice_slides::geom::outline(if s.geom == "custom" { "rect" } else { &s.geom }, sw, sh)).flatten();
                if let Some(o) = outline {
                    let o = pureoffice_slides::geom::transform(&o, sw, sh, s.rot, s.flip_h, s.flip_v);
                    let pts: Vec<(f32, f32)> = o.pts.iter().map(|&(px_, py)| (x + px_, y + py)).collect();
                    let width = s.line.map(|l| l.1).unwrap_or(0.75);
                    if s.arrow && pts.len() >= 2 && let Some((c, _)) = s.line {
                        let (a, b) = (pts[pts.len() - 2], pts[pts.len() - 1]);
                        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                        let len = (dx * dx + dy * dy).sqrt().max(0.01);
                        let (ux, uy, z) = (dx / len, dy / len, (width * 3.).max(5.));
                        let base = (b.0 - ux * z, b.1 - uy * z);
                        items.push(Item::Poly { pts: vec![b, (base.0 - uy * z / 2., base.1 + ux * z / 2.), (base.0 + uy * z / 2., base.1 - ux * z / 2.)], closed: true, fill: Some(rgba(c)), stroke: None, width: 0. });
                    }
                    items.push(Item::Poly { pts, closed: o.closed, fill: s.fill.map(rgba), stroke: s.line.map(|l| rgba(l.0)), width });
                } else if s.fill.is_some() || s.line.is_some() {
                    items.push(Item::Rect { x, y, w: sw, h: sh, fill: s.fill.map(rgba), stroke: s.line.map(|l| rgba(l.0)) });
                }
                let Some(t) = &s.text else { continue };
                // Lay the paragraphs out top-down, then shift for the anchor.
                let mut lines: Vec<(f32, Item)> = vec![];
                let mut cy = 0.;
                for para in &t.paras {
                    let first = para.runs.iter().find(|r| !r.text.is_empty());
                    let size = first.and_then(|r| r.size).unwrap_or(para.def_size) * t.scale.max(0.3);
                    let (b, it, u) = first.map(|r| (r.bold, r.italic, r.underline)).unwrap_or_default();
                    let color = first.and_then(|r| r.color).unwrap_or(t.color);
                    let mut text: String = para.runs.iter().map(|r| r.text.as_str()).collect();
                    if para.bullet && !text.is_empty() {
                        text = format!("•  {text}");
                    }
                    let align = match para.align { Align::Center => PdfAlign::Center, Align::Right => PdfAlign::Right, _ => PdfAlign::Left };
                    let indent = para.level as f32 * 27.;
                    for l in text.split('\n').flat_map(|seg| wrap(seg, size, sw - 14. - indent)) {
                        lines.push((cy, Item::Text { x: x + 7. + indent, y: 0., w: sw - 14. - indent, align, line: size * 1.2, spans: vec![span(l, size, b, it, u, color)] }));
                        cy += size * 1.2;
                    }
                }
                let off = match t.anchor { Anchor::Top => 3.6, Anchor::Middle => ((sh - cy) / 2.).max(0.), Anchor::Bottom => (sh - cy - 3.6).max(0.) };
                for (dy, mut item) in lines {
                    if let Item::Text { y: ty, .. } = &mut item {
                        *ty = y + off + dy;
                    }
                    items.push(item);
                }
            }
            PagePaint { items }
        })
        .collect();
    PdfDoc { w, h, scale: 1., pages }
}

/// Every sheet's used range on A4 pages: gridlines, values in their cell
/// alignment, bold / italic, column widths; a header row of letters is not
/// printed (like Excel's default).
pub fn sheet_doc(wb: &Workbook) -> PdfDoc {
    let (pw, ph, margin) = (595., 842., 40.);
    let m = &wb.model;
    let mut pages = vec![];
    for (si, _) in wb.sheet_names().iter().enumerate() {
        let sheet = si as u32;
        let (rows, cols) = wb.used(sheet);
        if rows == 0 {
            continue;
        }
        // Column bands that fit the page width; rows that fit its height.
        let widths: Vec<f32> = (1..=cols).map(|c| m.get_column_width(sheet, c).unwrap_or(90.) as f32 * 0.75).collect();
        let heights: Vec<f32> = (1..=rows).map(|r| m.get_row_height(sheet, r).unwrap_or(25.) as f32 * 0.75).collect();
        let mut bands = vec![];
        let mut c0 = 0;
        while c0 < widths.len() {
            let mut c1 = c0;
            let mut acc = 0.;
            while c1 < widths.len() && (acc + widths[c1] <= pw - 2. * margin || c1 == c0) {
                acc += widths[c1];
                c1 += 1;
            }
            bands.push((c0, c1));
            c0 = c1;
        }
        let mut r0 = 0;
        while r0 < heights.len() {
            let mut r1 = r0;
            let mut acc = 0.;
            while r1 < heights.len() && (acc + heights[r1] <= ph - 2. * margin || r1 == r0) {
                acc += heights[r1];
                r1 += 1;
            }
            for &(c0, c1) in &bands {
                let mut items = vec![];
                let mut y = margin;
                for r in r0..r1 {
                    let mut x = margin;
                    for c in c0..c1 {
                        let (cw, rh) = (widths[c], heights[r]);
                        items.push(Item::Rect { x, y, w: cw, h: rh, fill: None, stroke: Some(rgba(0xD0D0D0)) });
                        let (row, col) = (r as i32 + 1, c as i32 + 1);
                        let text = m.get_formatted_cell_value(sheet, row, col).unwrap_or_default();
                        if !text.is_empty() {
                            let st = m.get_cell_style(sheet, row, col).unwrap_or_default();
                            use pureoffice_sheet::calc::types::{CellType, HorizontalAlignment as H};
                            let numeric = matches!(m.get_cell_type(sheet, row, col), Ok(CellType::Number));
                            let align = match st.alignment.as_ref().map(|a| a.horizontal.clone()) {
                                Some(H::Center) | Some(H::CenterContinuous) => PdfAlign::Center,
                                Some(H::Right) => PdfAlign::Right,
                                Some(H::Left) => PdfAlign::Left,
                                _ if numeric => PdfAlign::Right,
                                _ => PdfAlign::Left,
                            };
                            let size = if st.font.sz > 0 { st.font.sz as f32 } else { 11. };
                            items.push(Item::Text { x: x + 3., y, w: cw - 6., align, line: rh, spans: vec![span(text, size, st.font.b, st.font.i, st.font.u, INK)] });
                        }
                        x += cw;
                    }
                    y += heights[r];
                }
                pages.push(PagePaint { items });
            }
            r0 = r1;
        }
    }
    if pages.is_empty() {
        pages.push(PagePaint::default());
    }
    PdfDoc { w: pw, h: ph, scale: 1., pages }
}

/// Ask where to save `name` and write `doc` there.
pub fn save<V: 'static>(name: String, doc: PdfDoc, window: &mut Window, cx: &mut Context<V>) {
    let rx = crate::transfer::save_path(&name, cx);
    cx.spawn_in(window, async move |_, _| {
        if let Some(path) = rx.await
            && let Err(e) = pureoffice_core::pdf::write(&doc, &path)
        {
            eprintln!("export pdf: {e}");
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{Presentation, Workbook, sheet_doc, slides_doc};

    fn inked(bytes: Vec<u8>) -> (usize, usize) {
        let pdf = pureoffice_pdf::Pdf::open(bytes).unwrap();
        let bm = pdf.render(0, 1.).unwrap();
        (pdf.len(), bm.rgba.chunks(4).filter(|p| p[0] < 120 && p[1] < 120 && p[2] < 120).count())
    }

    #[test]
    fn exports_a_deck() {
        let mut p = Presentation::new();
        p.slides[0].shapes[0].text = Some(pureoffice_slides::TextBody { paras: vec![pureoffice_slides::Para { runs: vec![pureoffice_slides::Run { text: "年度工作总结".into(), ..Default::default() }], def_size: 44., ..Default::default() }], scale: 1., ..Default::default() });
        p.add_slide(None, None);
        let mut star = pureoffice_slides::Shape::new(40, "Star", "star5", (0, 0, 2_000_000, 2_000_000));
        star.fill = Some(0x000000);
        star.rot = 20.;
        p.slides[1].shapes.push(star);
        let doc = slides_doc(&p);
        assert!(doc.pages[1].items.iter().any(|i| matches!(i, pureoffice_core::pdf::Item::Poly { closed: true, .. })));
        assert_eq!((doc.w as i32, doc.h as i32), (960, 540));
        let (pages, ink) = inked(pureoffice_core::pdf::render(&doc).unwrap());
        assert_eq!(pages, 2);
        assert!(ink > 200, "the title is drawn ({ink} dark px)");
    }

    #[test]
    fn exports_a_workbook() {
        let mut w = Workbook::new("t");
        for r in 1..=120 {
            w.model.set_user_input(0, r, 1, &format!("第{r}行")).unwrap();
            w.model.set_user_input(0, r, 2, &r.to_string()).unwrap();
        }
        w.model.evaluate();
        let doc = sheet_doc(&w);
        assert!(doc.pages.len() >= 2, "120 rows span pages");
        let (_, ink) = inked(pureoffice_core::pdf::render(&doc).unwrap());
        assert!(ink > 200);
    }
}
