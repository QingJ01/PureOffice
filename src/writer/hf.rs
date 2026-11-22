use crate::page::{HeaderFooter, HeaderFooterImage, PageSetup};
use pureoffice_core::pdf::{PdfAlign, Span};

const TEXT_LINE_HEIGHT: f32 = 14.;
const FALLBACK_IMAGE_SIDE: f32 = 24.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align { Left, Center, Right }

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text { text: String, placeholder: bool },
    Image(HeaderFooterImage),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub content: Content,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub y: f32,
    pub height: f32,
    pub parts: Vec<Placement>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub align: Align,
    pub visible: bool,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub header: Story,
    pub footer: Story,
}

#[derive(Clone)]
enum RawPart {
    Text { text: String, placeholder: bool },
    Image(HeaderFooterImage),
}

#[derive(Clone, Copy)]
struct Size { width: f32, height: f32 }

pub fn page_layout(setup: &PageSetup, number: usize, total: usize, section_first: bool, edit_header: bool, edit_footer: bool) -> Page {
    let effective = setup.effective_header_footer_for_page(number, section_first);
    let (page_width, page_height) = setup.size_px();
    let margins = setup.margins;
    let x = finite(margins.left, 0.).max(0.);
    let width = positive(page_width - margins.left - margins.right)
        .unwrap_or_else(|| positive(setup.content_w()).unwrap_or(1.));
    let header_y = finite(margins.header, margins.top);
    let header_rows = rows(effective.header, number, total, edit_header, "页眉…", width);
    let header_height = header_rows.iter().map(|row| row.height).sum::<f32>().max(TEXT_LINE_HEIGHT);
    let footer_rows = rows(effective.footer, number, total, edit_footer, "页脚…", width);
    let footer_height = footer_rows.iter().map(|row| row.height).sum::<f32>().max(TEXT_LINE_HEIGHT);
    let footer_bottom = finite(page_height - margins.footer - 12., page_height);
    let footer_band_bottom = footer_bottom + TEXT_LINE_HEIGHT;
    Page {
        header: Story {
            x, y: header_y, width, height: header_height,
            align: align(&effective.header.align), visible: !effective.header.is_empty() || edit_header,
            rows: header_rows,
        },
        footer: Story {
            x, y: footer_band_bottom - footer_height, width, height: footer_height,
            align: align(&effective.footer.align), visible: !effective.footer.is_empty() || edit_footer,
            rows: footer_rows,
        },
    }
}

fn rows(hf: &HeaderFooter, number: usize, total: usize, editing: bool, placeholder: &str, max_width: f32) -> Vec<Row> {
    let mut content = vec![Vec::<RawPart>::new()];
    let mut images: Vec<_> = hf.images.iter().collect();
    images.sort_by_key(|image| image.offset);
    let mut cursor = 0;
    for image in images {
        let mut offset = image.offset.min(hf.text.len());
        while offset > cursor && !hf.text.is_char_boundary(offset) { offset -= 1; }
        append_text(&mut content, display_text(&hf.text[cursor..offset], editing, number, total), false);
        content.last_mut().unwrap().push(RawPart::Image(image.clone()));
        cursor = offset;
    }
    let mut tail = display_text(&hf.text[cursor..], editing, number, total);
    if !editing && hf.page_number {
        if !tail.is_empty() && !tail.ends_with(' ') { tail.push(' '); }
        tail.push_str(&number.to_string());
    }
    append_text(&mut content, tail, false);
    if editing && hf.is_empty() {
        content[0].push(RawPart::Text { text: placeholder.to_string(), placeholder: true });
    }
    if content.is_empty() { content.push(Vec::new()); }

    let align = align(&hf.align);
    let mut top = 0.;
    content.into_iter().map(|parts| {
        let measured: Vec<_> = parts.into_iter().map(|part| {
            let (content, size) = match part {
                RawPart::Text { text, placeholder } => {
                    let width = text_width(&text).min(max_width).max(0.);
                    (Content::Text { text, placeholder }, Size { width, height: TEXT_LINE_HEIGHT })
                }
                RawPart::Image(image) => {
                    let size = image_size(&image, max_width);
                    (Content::Image(image), size)
                }
            };
            (content, size)
        }).collect();
        let row_width = measured.iter().map(|(_, size)| size.width).sum::<f32>();
        let row_height = measured.iter().map(|(_, size)| size.height).fold(TEXT_LINE_HEIGHT, f32::max);
        let start_x = match align {
            Align::Left => 0.,
            Align::Center => ((max_width - row_width) / 2.).max(0.),
            Align::Right => (max_width - row_width).max(0.),
        };
        let mut left = start_x;
        let placements = measured.into_iter().map(|(content, size)| {
            let placement = Placement { content, x: left, y: (row_height - size.height) / 2., width: size.width, height: size.height };
            left += size.width;
            placement
        }).collect();
        let row = Row { y: top, height: row_height, parts: placements };
        top += row_height;
        row
    }).collect()
}

fn append_text(rows: &mut Vec<Vec<RawPart>>, text: String, placeholder: bool) {
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 { rows.push(Vec::new()); }
        if !line.is_empty() { rows.last_mut().unwrap().push(RawPart::Text { text: line.to_string(), placeholder }); }
    }
}

fn display_text(text: &str, editing: bool, number: usize, total: usize) -> String {
    if editing { text.to_string() }
    else { text.replace("{page}", &number.to_string()).replace("{total}", &total.to_string()) }
}

fn text_width(text: &str) -> f32 {
    if text.is_empty() { return 0.; }
    let span = Span {
        text: text.to_string(), font: crate::editor_theme::body_font().to_string(), size: 10.,
        bold: false, italic: false, color: pureoffice_core::palette::Rgba { r: 0, g: 0, b: 0, a: 1. },
        bg: None, underline: false, strike: false,
    };
    let measured = pureoffice_core::pdf::text_width(&[span]);
    if measured.is_finite() && measured > 0. { measured } else { (text.chars().count() as f32 * 5.).min(10_000.) }
}

fn image_size(image: &HeaderFooterImage, max_width: f32) -> Size {
    let natural = super::images::header_footer_natural_size(&image.src)
        .and_then(|(width, height)| positive(width).zip(positive(height)))
        .unwrap_or((FALLBACK_IMAGE_SIDE, FALLBACK_IMAGE_SIDE));
    let ratio = natural.1 / natural.0;
    let requested_width = image.width.and_then(positive);
    let requested_height = image.height.and_then(positive);
    let width = requested_width.unwrap_or_else(|| requested_height.map_or(natural.0, |height| height / ratio));
    let height = requested_height.unwrap_or(width * ratio);
    let scale = (max_width / width).min(1.);
    Size { width: (width * scale).max(f32::MIN_POSITIVE), height: (height * scale).max(f32::MIN_POSITIVE) }
}

fn positive(value: f32) -> Option<f32> {
    (value.is_finite() && value > 0.).then_some(value)
}

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else if fallback.is_finite() { fallback } else { 0. }
}

pub fn align(value: &str) -> Align {
    match value { "left" => Align::Left, "right" => Align::Right, _ => Align::Center }
}

impl From<Align> for PdfAlign {
    fn from(value: Align) -> Self {
        match value { Align::Left => Self::Left, Align::Center => Self::Center, Align::Right => Self::Right }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imported_image() -> HeaderFooterImage {
        let imported = pureoffice_core::docx::import(
            include_bytes!("../../crates/core/tests/fixtures/qa3354134-inherited-image-titlepg.docx"),
            &Default::default(),
        ).unwrap();
        imported.page.header.images.first().unwrap().clone()
    }

    #[test]
    fn footer_rows_measure_tall_images_multiline_text_and_bottom_anchor() {
        let mut setup = PageSetup::default();
        setup.footer.text = "Footer line one\nFooter line two".into();
        setup.footer.align = "unknown".into();
        setup.footer.images = vec![HeaderFooterImage { offset: 0, src: imported_image().src, width: Some(20.), height: Some(40.), crop: Some([0.1, 0.2, 0.1, 0.2]) }];
        let layout = page_layout(&setup, 1, 1, false, false, false);
        assert_eq!(layout.footer.align, Align::Center);
        assert_eq!(layout.footer.rows.len(), 2);
        assert_eq!(layout.footer.rows[0].height, 40.);
        assert_eq!(layout.footer.rows[1].height, TEXT_LINE_HEIGHT);
        assert_eq!(layout.footer.rows[1].y, 40.);
        assert_eq!(layout.footer.y + layout.footer.height, setup.size_px().1 - setup.margins.footer - 12. + TEXT_LINE_HEIGHT);
        let image = &layout.footer.rows[0].parts[0];
        assert_eq!((image.width, image.height), (20., 40.));
        assert!(matches!(&image.content, Content::Image(image) if image.crop == Some([0.1, 0.2, 0.1, 0.2])));
    }

    #[test]
    fn single_line_footer_keeps_legacy_top_anchor() {
        let mut setup = PageSetup::default();
        setup.footer.text = "Footer line".into();
        let layout = page_layout(&setup, 1, 1, false, false, false);
        assert_eq!(layout.footer.y, setup.size_px().1 - setup.margins.footer - 12.);
        assert_eq!(layout.footer.rows[0].y, 0.);
    }

    #[test]
    fn unset_image_dimensions_keep_natural_ratio_and_scale_to_content_width() {
        let mut image = imported_image();
        image.width = None;
        image.height = None;
        let natural = super::super::images::header_footer_natural_size(&image.src).unwrap();
        let mut story = HeaderFooter::default();
        story.align = "left".into();
        story.images = vec![image];
        let row = rows(&story, 1, 1, false, "页眉…", 32.).remove(0);
        let image = &row.parts[0];
        assert_eq!(image.width, 32.);
        assert!((image.height / image.width - natural.1 / natural.0).abs() < 0.001);
        assert!(image.width.is_finite() && image.height.is_finite() && image.width > 0. && image.height > 0.);
    }

    #[test]
    fn blank_first_story_has_an_edit_placeholder_and_preserves_field_text() {
        let mut setup = PageSetup::default();
        setup.title_page = true;
        let blank = page_layout(&setup, 1, 1, true, true, false);
        assert!(blank.header.visible);
        assert!(blank.header.rows[0].parts.iter().any(|part| matches!(&part.content, Content::Text { text, placeholder: true } if text == "页眉…")));
        assert!(blank.header.rows[0].parts[0].width > 0.);

        setup.header_first = Some(HeaderFooter { text: "{page}/{total}".into(), ..Default::default() });
        let edit = page_layout(&setup, 2, 5, true, true, false);
        assert!(edit.header.rows[0].parts.iter().any(|part| matches!(&part.content, Content::Text { text, placeholder: false } if text == "{page}/{total}")));
        let painted = page_layout(&setup, 2, 5, true, false, false);
        assert!(painted.header.rows[0].parts.iter().any(|part| matches!(&part.content, Content::Text { text, .. } if text == "2/5")));
    }
}
