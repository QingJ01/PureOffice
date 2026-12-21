//! Page geometry: paper, margins, header/footer and the unit conversions the
//! writer, the DOCX exporter and the PDF exporter all share. No GPUI here.
//!
//! Units: the model works in px at 96 dpi (1 in = 96 px); DOCX wants twips
//! (1 in = 1440 twips, so 1 px = 15 twips); printing wants points (1 pt =
//! 96/72 px). A4 in twips is 11906 × 16838 and Word's default margins are
//! 1440 / 1800 twips — the same numbers PureOffice writes into `w:pgMar`.

use serde::{Deserialize, Deserializer, Serialize};
use crate::model::SectionBreak;

/// 96 dpi: one inch is 1440 twips and 96 px.
pub const TWIPS_PER_PX: f32 = 15.;
pub const PX_PER_PT: f32 = 96. / 72.;
/// mm → px at 96 dpi.
pub const PX_PER_MM: f32 = 96. / 25.4;
/// `ST_TwipsMeasure` is unsigned 32-bit; page geometry uses signed `i32` twips.
pub const MAX_PAGE_TWIPS: i32 = i32::MAX;

pub fn px_to_twips(px: f32) -> i32 {
    (px * TWIPS_PER_PX).round() as i32
}

pub fn twips_to_px(tw: i32) -> f32 {
    tw as f32 / TWIPS_PER_PX
}

pub fn px_to_pt(px: f32) -> f32 {
    px / PX_PER_PT
}

pub fn pt_to_px(pt: f32) -> f32 {
    pt * PX_PER_PT
}

pub fn mm_to_px(mm: f32) -> f32 {
    mm * PX_PER_MM
}

pub fn px_to_mm(px: f32) -> f32 {
    px / PX_PER_MM
}

/// Paper sizes, in millimetres (the list PureOffice's 页面布局 offers).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Paper {
    #[default]
    A4,
    A3,
    A5,
    /// B5 (JIS): 182 × 257 mm.
    B5,
    /// 16 开: 184 × 260 mm.
    K16,
    Letter,
    Legal,
}

impl Paper {
    /// (width, height) in mm, portrait.
    pub fn mm(self) -> (f32, f32) {
        match self {
            Paper::A4 => (210., 297.),
            Paper::A3 => (297., 420.),
            Paper::A5 => (148., 210.),
            Paper::B5 => (182., 257.),
            Paper::K16 => (184., 260.),
            Paper::Letter => (215.9, 279.4),
            Paper::Legal => (215.9, 355.6),
        }
    }

    /// The label the Ribbon shows (`A4`, `16 开`, …).
    pub fn label(self) -> &'static str {
        match self {
            Paper::A4 => "A4",
            Paper::A3 => "A3",
            Paper::A5 => "A5",
            Paper::B5 => "B5",
            Paper::K16 => "16 开",
            Paper::Letter => "Letter",
            Paper::Legal => "Legal",
        }
    }

    /// Portrait size in px at 96 dpi.
    pub fn px(self) -> (f32, f32) {
        let (w, h) = self.mm();
        (mm_to_px(w), mm_to_px(h))
    }
}

/// Page margins, in px at 96 dpi. `header`/`footer` are the distances from the
/// paper edge to the header/footer baseline area.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Margins {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    /// 1.5 cm, Word's default (`w:pgMar/@w:header` = 850 twips).
    pub header: f32,
    /// 1.75 cm, Word's default (`w:pgMar/@w:footer` = 992 twips).
    pub footer: f32,
}

impl Default for Margins {
    fn default() -> Self {
        // Word zh-CN 默认：上下 2.54 cm，左右 3.17 cm；页眉 1.5 cm，页脚 1.75 cm。
        Margins { top: 96., bottom: 96., left: 120., right: 120., header: 850. / TWIPS_PER_PX, footer: 992. / TWIPS_PER_PX }
    }
}

impl Margins {
    pub fn all(px: f32) -> Self {
        Margins { top: px, bottom: px, left: px, right: px, ..Default::default() }
    }

    pub fn from_mm(top: f32, bottom: f32, left: f32, right: f32) -> Self {
        Margins { top: mm_to_px(top), bottom: mm_to_px(bottom), left: mm_to_px(left), right: mm_to_px(right), ..Default::default() }
    }

    /// The presets are Word's twip values, so a round trip through DOCX keeps
    /// them exact (`1440` / `1800`, not `1440` / `1803`).
    pub fn from_twips(top: i32, bottom: i32, left: i32, right: i32) -> Self {
        Margins { top: twips_to_px(top), bottom: twips_to_px(bottom), left: twips_to_px(left), right: twips_to_px(right), ..Default::default() }
    }

    /// 普通：上下 2.54 / 左右 3.18 cm（Word 1440 / 1800 twips）.
    pub fn normal() -> Self {
        Self::from_twips(1440, 1440, 1800, 1800)
    }

    /// 窄：四周 1.27 cm（720 twips）.
    pub fn narrow() -> Self {
        Self::from_twips(720, 720, 720, 720)
    }

    /// 适中：上下 2.54 / 左右 1.91 cm（1440 / 1080 twips）.
    pub fn moderate() -> Self {
        Self::from_twips(1440, 1440, 1080, 1080)
    }

    /// 宽：上下 2.54 / 左右 5.08 cm（1440 / 2880 twips）.
    pub fn wide() -> Self {
        Self::from_twips(1440, 1440, 2880, 2880)
    }

    /// 公文（GB/T 9704）：上 3.7 / 下 3.5 / 左 2.8 / 右 2.6 cm.
    pub fn gongwen() -> Self {
        Self::from_twips(2098, 1984, 1587, 1474)
    }

    /// The label for the 页边距 dropdown.
    pub fn label(&self) -> &'static str {
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        if near(self.top, 96.) && near(self.left, 120.) {
            "普通"
        } else if near(self.top, 48.) && near(self.left, 48.) {
            "窄"
        } else if near(self.top, 96.) && near(self.left, 72.) {
            "适中"
        } else if near(self.top, 96.) && near(self.left, 192.) {
            "宽"
        } else {
            "自定义"
        }
    }
}

/// 页眉 / 页脚: one line of text, optionally with the page number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HeaderFooterImage {
    /// UTF-8 byte offset in `HeaderFooter::text` where this image occurs.
    pub offset: usize,
    pub src: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[f32; 4]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HeaderFooter {
    /// `{page}` / `{total}` are substituted when drawn and exported.
    pub text: String,
    /// Draw/emit the page number field as well.
    pub page_number: bool,
    /// "left" | "center" | "right".
    pub align: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<HeaderFooterImage>,
}

impl HeaderFooter {
    pub fn centered(number: bool) -> Self {
        HeaderFooter { text: String::new(), page_number: number, align: "center".into(), ..Default::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && !self.page_number && self.images.is_empty()
    }

    /// The line as displayed for page `page` of `total`.
    pub fn render(&self, page: usize, total: usize) -> String {
        let mut out = self.text.replace("{page}", &page.to_string()).replace("{total}", &total.to_string());
        if self.page_number {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(&format!("{page}"));
        }
        out
    }

    /// M9: `text` may carry `\n` — the painter lays out each line and the
    /// band grows by line count. The page number stays on the last line.
    pub fn render_lines(&self, page: usize, total: usize) -> Vec<String> {
        self.render(page, total).split('\n').map(|s| s.to_string()).collect()
    }

    pub fn set_text_preserving_images(&mut self, text: String) {
        let old=&self.text;
        let mut prefix=0;
        for (before,after) in old.chars().zip(text.chars()) {
            if before!=after { break; }
            prefix+=before.len_utf8();
        }
        let mut suffix=0;
        for (before,after) in old[prefix..].chars().rev().zip(text[prefix..].chars().rev()) {
            if before!=after { break; }
            suffix+=before.len_utf8();
        }
        let old_changed_end=old.len()-suffix;
        let new_changed_end=text.len()-suffix;
        for image in &mut self.images {
            let offset=previous_char_boundary(old,image.offset);
            let mapped=if offset<=prefix { offset }
                else if offset>=old_changed_end { new_changed_end+(offset-old_changed_end) }
                else { prefix };
            image.offset=previous_char_boundary(&text,mapped);
        }
        self.text=text;
    }

    /// M9: line count the band needs (for its on-screen height). Same
    /// `split('\n')` as `render_lines` so a trailing newline counts too.
    pub fn line_count(&self) -> usize {
        self.text.split('\n').count().max(1)
    }
}

fn previous_char_boundary(text:&str,offset:usize)->usize {
    let mut offset=offset.min(text.len());
    while !text.is_char_boundary(offset) { offset-=1; }
    offset
}

#[derive(Clone, Copy)]
pub struct EffectiveHeaderFooter<'a> {
    pub header: &'a HeaderFooter,
    pub footer: &'a HeaderFooter,
    pub even: bool,
    pub first: bool,
}

static EMPTY_HEADER_FOOTER: HeaderFooter = HeaderFooter { text: String::new(), page_number: false, align: String::new(), images: Vec::new() };

/// Everything about a page that is not the document body.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(default)]
pub struct PageSetup {
    pub paper: Paper,
    /// Custom portrait-base width and height in mm. `None` preserves legacy presets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_paper_mm: Option<(f32, f32)>,
    #[serde(default, skip_serializing_if = "SectionBreak::is_next_page")]
    pub section_start: SectionBreak,
    /// false: 横向 (width and height swap).
    pub portrait: bool,
    pub margins: Margins,
    pub header: HeaderFooter,
    pub footer: HeaderFooter,
    /// 首页不同 (`w:titlePg`).
    pub title_page: bool,
    /// 奇偶页不同 (`w:evenAndOddHeaders` in settings.xml). When true, Word
    /// shows `header`/`footer` on odd pages and `header_even`/`footer_even`
    /// on even pages.
    pub even_odd: bool,
    /// Even-page header/footer (`w:type="even"` references). Inert unless
    /// `even_odd`; `header` keeps covering every page when off.
    pub header_even: HeaderFooter,
    pub footer_even: HeaderFooter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_first: Option<HeaderFooter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer_first: Option<HeaderFooter>,
    /// 页面颜色 (docx `w:document/w:background/@w:color`, RGB). Document-wide:
    /// the writer reads it from the document setup, never from a section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_color: Option<u32>,
    /// 水印: document-wide like `page_color` (every header part carries it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark: Option<Watermark>,
    /// 页面边框 (`w:pgBorders`), per section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub borders: Option<PageBorders>,
    /// 分栏 (`w:cols`), per section; `None` = one column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<Columns>,
}

/// A border line's look: `w:val` style, RGB color, width in pt and the
/// gap to the text in pt (page and paragraph borders share it).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BorderLine {
    pub style: LineStyle,
    pub color: u32,
    pub width: f32,
    pub space: f32,
}

impl Default for BorderLine {
    fn default() -> Self { BorderLine { style: LineStyle::Single, color: 0, width: 0.5, space: 4. } }
}

impl BorderLine {
    /// The OOXML border element `<w:{side} …/>` (`w:sz` in eighths of a pt).
    pub fn ooxml(&self, side: &str) -> String {
        format!("<w:{side} w:val=\"{}\" w:sz=\"{}\" w:space=\"{}\" w:color=\"{:06X}\"/>", self.style.ooxml(), (self.width * 8.).round().clamp(2., 96.) as u32, self.space.round().clamp(0., 31.) as u32, self.color & 0xFF_FFFF)
    }
    /// Parse `w:val`/`w:sz`/`w:space`/`w:color` (`nil`/`none` → `None`).
    pub fn from_attrs(val: Option<&str>, sz: Option<&str>, space: Option<&str>, color: Option<&str>) -> Option<BorderLine> {
        let style = LineStyle::of(val?)?;
        Some(BorderLine { style, color: color.filter(|c| c.len() == 6).and_then(|c| u32::from_str_radix(c, 16).ok()).unwrap_or(0), width: sz.and_then(|v| v.parse::<f32>().ok()).map_or(0.5, |v| v / 8.), space: space.and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineStyle { #[default] Single, Double, Dotted, Dashed, Thick, Wave }

impl LineStyle {
    pub const ALL: [(LineStyle, &'static str, &'static str); 6] = [(LineStyle::Single, "单实线", "Single"), (LineStyle::Double, "双线", "Double"), (LineStyle::Dotted, "点线", "Dotted"), (LineStyle::Dashed, "虚线", "Dashed"), (LineStyle::Thick, "粗线", "Thick"), (LineStyle::Wave, "波浪线", "Wave")];
    pub fn ooxml(self) -> &'static str { match self { Self::Single => "single", Self::Double => "double", Self::Dotted => "dotted", Self::Dashed => "dashed", Self::Thick => "thick", Self::Wave => "wave" } }
    pub fn of(v: &str) -> Option<Self> { match v { "nil" | "none" => None, "double" => Some(Self::Double), "dotted" => Some(Self::Dotted), "dashed" | "dashSmallGap" | "dotDash" | "dotDotDash" => Some(Self::Dashed), "thick" => Some(Self::Thick), "wave" | "doubleWave" => Some(Self::Wave), _ => Some(Self::Single) } }
}

/// 页面边框: one line on the chosen sides, measured from the text or the
/// page edge, on all pages / only the first / all but the first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageBorders {
    pub line: BorderLine,
    /// top, left, bottom, right.
    pub sides: [bool; 4],
    /// `w:offsetFrom="page"` (space is then from the page edge).
    pub from_page: bool,
    pub apply: BorderApply,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BorderApply { #[default] All, FirstOnly, NotFirst }

impl BorderApply {
    pub fn shows(self, section_first: bool) -> bool { match self { Self::All => true, Self::FirstOnly => section_first, Self::NotFirst => !section_first } }
}

impl PageBorders {
    /// `w:pgBorders` (schema order top, left, bottom, right).
    pub fn ooxml(&self) -> String {
        let display = match self.apply { BorderApply::All => "", BorderApply::FirstOnly => " w:display=\"firstPage\"", BorderApply::NotFirst => " w:display=\"notFirstPage\"" };
        let offset = if self.from_page { " w:offsetFrom=\"page\"" } else { "" };
        let sides: String = ["top", "left", "bottom", "right"].iter().zip(self.sides).filter(|(_, on)| *on).map(|(side, _)| self.line.ooxml(side)).collect();
        format!("<w:pgBorders{display}{offset}>{sides}</w:pgBorders>")
    }
    /// The border rectangle on a page of `w`×`h` px with `margins`: (x, y, w, h).
    pub fn rect(&self, w: f32, h: f32, m: &Margins) -> (f32, f32, f32, f32) {
        let gap = self.line.space * PX_PER_PT;
        if self.from_page { (gap, gap, w - 2. * gap, h - 2. * gap) } else { (m.left - gap, m.top - gap, w - m.left - m.right + 2. * gap, h - m.top - m.bottom + 2. * gap) }
    }
}

/// 分栏: `count` columns `space` px apart, equal unless `widths` (px)
/// gives each one (偏左 / 偏右); `separator` draws 分隔线.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Columns {
    pub count: u8,
    pub space: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widths: Vec<f32>,
    #[serde(default)]
    pub separator: bool,
}

impl Columns {
    /// Column (x offset, width) inside a `content_w` px column area.
    pub fn layout(&self, content_w: f32) -> Vec<(f32, f32)> {
        let n = self.count.clamp(1, 12) as usize;
        let space = self.space.max(0.).min(content_w / n as f32 * 0.5);
        let widths: Vec<f32> = if self.widths.len() == n && self.widths.iter().all(|w| *w > 0.) {
            let total: f32 = self.widths.iter().sum::<f32>();
            let avail = content_w - space * (n - 1) as f32;
            self.widths.iter().map(|w| w / total * avail).collect()
        } else { vec![(content_w - space * (n - 1) as f32) / n as f32; n] };
        let mut x = 0.;
        widths.into_iter().map(|w| { let at = x; x += w + space; (at, w.max(8.)) }).collect()
    }
    /// `w:cols`.
    pub fn ooxml(&self, content_w: f32) -> String {
        let sep = if self.separator { " w:sep=\"1\"" } else { "" };
        let space = px_to_twips(self.space);
        if self.widths.len() == self.count as usize && self.count > 1 {
            let cols: String = self.layout(content_w).iter().enumerate().map(|(i, (_, w))| format!("<w:col w:w=\"{}\"{}/>", px_to_twips(*w), if i + 1 < self.count as usize { format!(" w:space=\"{space}\"") } else { String::new() })).collect();
            format!("<w:cols w:num=\"{}\"{sep} w:space=\"{space}\" w:equalWidth=\"0\">{cols}</w:cols>", self.count)
        } else { format!("<w:cols w:num=\"{}\"{sep} w:space=\"{space}\"/>", self.count.max(1)) }
    }
}

/// 水印: a big tilted or flat word behind the text, or a washed-out picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Watermark {
    Text {
        text: String,
        font: String,
        /// pt; 0 = 自动 (fits the page width).
        size: f32,
        color: u32,
        /// 半透明.
        semi: bool,
        /// 斜式 (45° up); `false` = 水平.
        diagonal: bool,
    },
    Image {
        /// A data URI or library path, like header images.
        src: String,
        /// Scale against the picture's size; 0 = 自动 (fits the text area).
        scale: f32,
        /// 冲蚀 (washed out).
        washout: bool,
    },
}

impl Watermark {
    pub fn text(text: &str) -> Watermark { Watermark::Text { text: text.into(), font: "宋体".into(), size: 0., color: 0xC0C0C0, semi: true, diagonal: true } }
    /// A text watermark's pt size: explicit, or what fills ~70% of the
    /// content width along its slant.
    pub fn text_size(&self, content_w: f32) -> f32 {
        match self {
            Watermark::Text { text, size, diagonal, .. } if *size <= 0. => {
                let ems = text.chars().map(|c| if c.is_ascii() { 0.55 } else { 1. }).sum::<f32>().max(1.);
                (content_w * if *diagonal { 0.95 } else { 0.75 } / ems / PX_PER_PT).clamp(12., 200.)
            }
            Watermark::Text { size, .. } => *size,
            Watermark::Image { .. } => 0.,
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct PageSetupSerde {
    paper: Paper,
    custom_paper_mm: Option<(f32, f32)>,
    section_start: SectionBreak,
    portrait: bool,
    margins: Margins,
    header: HeaderFooter,
    footer: HeaderFooter,
    title_page: bool,
    even_odd: bool,
    header_even: HeaderFooter,
    footer_even: HeaderFooter,
    header_first: Option<HeaderFooter>,
    footer_first: Option<HeaderFooter>,
    page_color: Option<u32>,
    watermark: Option<Watermark>,
    borders: Option<PageBorders>,
    columns: Option<Columns>,
}

impl Default for PageSetupSerde {
    fn default() -> Self {
        let setup = PageSetup::default();
        Self {
            paper: setup.paper,
            custom_paper_mm: setup.custom_paper_mm,
            section_start: setup.section_start,
            portrait: setup.portrait,
            margins: setup.margins,
            header: setup.header,
            footer: setup.footer,
            title_page: setup.title_page,
            even_odd: setup.even_odd,
            header_even: setup.header_even,
            footer_even: setup.footer_even,
            header_first: setup.header_first,
            footer_first: setup.footer_first,
            page_color: setup.page_color,
            watermark: setup.watermark,
            borders: setup.borders,
            columns: setup.columns,
        }
    }
}

impl<'de> Deserialize<'de> for PageSetup {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;
        let value = PageSetupSerde::deserialize(deserializer)?;
        let setup = Self {
            paper: value.paper,
            custom_paper_mm: value.custom_paper_mm,
            section_start: value.section_start,
            portrait: value.portrait,
            margins: value.margins,
            header: value.header,
            footer: value.footer,
            title_page: value.title_page,
            even_odd: value.even_odd,
            header_even: value.header_even,
            footer_even: value.footer_even,
            header_first: value.header_first,
            footer_first: value.footer_first,
            page_color: value.page_color.map(|c| c & 0xFF_FFFF),
            watermark: value.watermark,
            borders: value.borders,
            columns: value.columns.filter(|c| c.count > 1),
        };
        setup.validate_paper_size().map_err(D::Error::custom)?;
        Ok(setup)
    }
}

impl Default for PageSetup {
    fn default() -> Self {
        PageSetup {
            paper: Paper::A4,
            custom_paper_mm: None,
            section_start: SectionBreak::NextPage,
            portrait: true,
            margins: Margins::default(),
            header: HeaderFooter::default(),
            footer: HeaderFooter::centered(true),
            title_page: false,
            even_odd: false,
            header_even: HeaderFooter::default(),
            footer_even: HeaderFooter::default(),
            header_first: None,
            footer_first: None,
            page_color: None,
            watermark: None,
            borders: None,
            columns: None,
        }
    }
}

/// The twips `w:sectPr` needs, in the order DOCX writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SectPr {
    pub pg_w: i32,
    pub pg_h: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
    pub header: i32,
    pub footer: i32,
}

impl PageSetup {
    /// Select the visible header and footer for a one-based page number.
    pub fn effective_header_footer(&self, page_number: usize) -> EffectiveHeaderFooter<'_> {
        self.effective_header_footer_for_page(page_number, page_number == 1)
    }

    pub fn effective_header_footer_for_page(&self, page_number: usize, section_first: bool) -> EffectiveHeaderFooter<'_> {
        if self.title_page && section_first {
            return EffectiveHeaderFooter {
                header: self.header_first.as_ref().unwrap_or(&EMPTY_HEADER_FOOTER),
                footer: self.footer_first.as_ref().unwrap_or(&EMPTY_HEADER_FOOTER),
                even: false,
                first: true,
            };
        }
        let even = self.even_odd && page_number.is_multiple_of(2);
        if even {
            EffectiveHeaderFooter { header: &self.header_even, footer: &self.footer_even, even, first: false }
        } else {
            EffectiveHeaderFooter { header: &self.header, footer: &self.footer, even, first: false }
        }
    }

    pub fn validate_paper_size(&self) -> Result<(), &'static str> {
        if let Some((w, h)) = self.custom_paper_mm
            && (!valid_custom_mm(w) || !valid_custom_mm(h))
        {
            return Err("Custom paper dimensions must be finite, positive, and DOCX-representable");
        }
        Ok(())
    }

    pub fn effective_paper_mm(&self) -> (f32, f32) {
        self.custom_paper_mm.unwrap_or_else(|| self.paper.mm())
    }

    pub fn size_mm(&self) -> (f32, f32) {
        let (w, h) = self.effective_paper_mm();
        if self.portrait { (w, h) } else { (h, w) }
    }

    /// Paper size in px, honouring the orientation.
    pub fn size_px(&self) -> (f32, f32) {
        let (w, h) = self.size_mm();
        (mm_to_px(w), mm_to_px(h))
    }

    /// Text column width in px (paper minus left/right margins).
    pub fn content_w(&self) -> f32 {
        (self.size_px().0 - self.margins.left - self.margins.right).max(0.)
    }

    /// Text column height in px (paper minus top/bottom margins). Headers and
    /// footers live inside the margins, so they do not shrink this.
    pub fn content_h(&self) -> f32 {
        (self.size_px().1 - self.margins.top - self.margins.bottom).max(0.)
    }

    /// "A4 (21.0 × 29.7 厘米)" for the Ribbon's 当前 summary.
    pub fn summary(&self) -> String {
        let (w, h) = self.size_mm();
        let (l, r, t, b) = (px_to_mm(self.margins.left), px_to_mm(self.margins.right), px_to_mm(self.margins.top), px_to_mm(self.margins.bottom));
        format!(
            "纸张: {} ({:.1} × {:.1} 厘米)\n上下边距: {:.2} / {:.2} 厘米\n左右边距: {:.2} / {:.2} 厘米",
            if self.custom_paper_mm.is_some() { "自定义" } else { self.paper.label() },
            w / 10.,
            h / 10.,
            t / 10.,
            b / 10.,
            l / 10.,
            r / 10.,
        )
    }

    /// The `w:pgSz` / `w:pgMar` numbers (PureOffice writes 11906 × 16838 and
    /// 1440 / 1800 / 850 / 992 for the defaults).
    pub fn sect_pr(&self) -> SectPr {
        let (w, h) = self.size_px();
        SectPr {
            pg_w: px_to_twips(w),
            pg_h: px_to_twips(h),
            top: px_to_twips(self.margins.top),
            right: px_to_twips(self.margins.right),
            bottom: px_to_twips(self.margins.bottom),
            left: px_to_twips(self.margins.left),
            header: px_to_twips(self.margins.header),
            footer: px_to_twips(self.margins.footer),
        }
    }

    /// True for the stock A4 setup — lets `Meta` skip writing the default.
    pub fn is_word_default(&self) -> bool {
        *self == PageSetup::default()
    }
}

fn valid_custom_mm(mm: f32) -> bool {
    if !mm.is_finite() || mm <= 0. {
        return false;
    }
    let twips = mm as f64 * 1440. / 25.4;
    let rounded = twips.round();
    rounded >= 1. && rounded <= MAX_PAGE_TWIPS as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn px_and_twips_round_trip() {
        assert_eq!(px_to_twips(96.), 1440);
        assert_eq!(px_to_twips(120.), 1800);
        assert!((twips_to_px(1440) - 96.).abs() < 1e-4);
        assert!((px_to_pt(96.) - 72.).abs() < 1e-4);
        assert!((pt_to_px(72.) - 96.).abs() < 1e-4);
        assert!((mm_to_px(25.4) - 96.).abs() < 1e-3);
        assert!((px_to_mm(96.) - 25.4).abs() < 1e-3);
    }

    #[test]
    fn a4_is_11906_by_16838_twips() {
        let s = PageSetup::default().sect_pr();
        assert_eq!((s.pg_w, s.pg_h), (11906, 16838));
        assert_eq!((s.top, s.bottom, s.left, s.right), (1440, 1440, 1800, 1800));
        assert_eq!((s.header, s.footer), (850, 992));
    }

    #[test]
    fn a4_content_box() {
        let p = PageSetup::default();
        let (w, h) = p.size_px();
        assert!((w - 793.7).abs() < 0.5, "A4 width {w}");
        assert!((h - 1122.5).abs() < 0.5, "A4 height {h}");
        assert!((p.content_w() - (w - 240.)).abs() < 1e-3);
        assert!((p.content_h() - (h - 192.)).abs() < 1e-3);
    }

    #[test]
    fn landscape_swaps_the_sides() {
        let mut p = PageSetup::default();
        let portrait = p.size_px();
        p.portrait = false;
        let landscape = p.size_px();
        assert_eq!((landscape.0, landscape.1), (portrait.1, portrait.0));
        assert!(p.sect_pr().pg_w > p.sect_pr().pg_h);
    }

    #[test]
    fn margin_presets_match_word() {
        assert_eq!(Margins::normal().label(), "普通");
        assert_eq!(Margins::narrow().label(), "窄");
        assert_eq!(Margins::moderate().label(), "适中");
        assert_eq!(Margins::wide().label(), "宽");
        assert_eq!(Margins::gongwen().label(), "自定义");
        assert_eq!(px_to_twips(Margins::narrow().top), 720); // 1.27 cm
        assert_eq!(px_to_twips(Margins::moderate().left), 1080); // 1.91 cm
    }

    #[test]
    fn footer_page_number() {
        let mut f = HeaderFooter::centered(true);
        assert_eq!(f.render(1, 3), "1");
        assert_eq!(f.render(2, 3), "2");
        f.text = "第 {page} 页，共 {total} 页".into();
        f.page_number = false;
        assert_eq!(f.render(2, 3), "第 2 页，共 3 页");
        assert!(HeaderFooter::default().is_empty());
    }

    #[test]
    fn multiline_header_footer() {
        // M9: '\n' splits lines; the band height follows render_lines exactly,
        // including a trailing newline, and the page number lands on the last line.
        let mut f = HeaderFooter::default();
        f.text = "标题行\n副标题".into();
        assert_eq!(f.line_count(), 2);
        assert_eq!(f.render_lines(1, 2), vec!["标题行", "副标题"]);
        f.text.push('\n');
        assert_eq!(f.line_count(), 3);
        assert_eq!(f.render_lines(1, 2), vec!["标题行", "副标题", ""]);
        f.text = "第 {page} 页\n共 {total} 页".into();
        f.page_number = true;
        assert_eq!(f.render_lines(2, 5), vec!["第 2 页", "共 5 页 2"]);
        f.page_number = false;
        assert_eq!(f.render_lines(0, 0), vec!["第 0 页", "共 0 页"]);
        assert_eq!(HeaderFooter::default().line_count(), 1);
    }

    #[test]
    fn serde_round_trip_and_missing_fields() {
        let p = PageSetup::default();
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<PageSetup>(&json).unwrap(), p);
        // An older index.json has no page setup at all.
        assert_eq!(serde_json::from_str::<PageSetup>("{}").unwrap(), PageSetup::default());
        // A partial object keeps the defaults for what it omits.
        let partial: PageSetup = serde_json::from_str(r#"{"paper":"a3","portrait":false}"#).unwrap();
        assert_eq!(partial.paper, Paper::A3);
        assert!(!partial.portrait);
        assert_eq!(partial.margins, Margins::default());
    }

    #[test]
    fn first_header_footer_selection_is_section_aware_and_does_not_fall_back() {
        let mut setup = PageSetup::default();
        setup.title_page = true;
        setup.even_odd = true;
        setup.header.text = "default".into();
        setup.header_even.text = "even".into();
        assert!(setup.effective_header_footer_for_page(1, true).header.is_empty());
        setup.header_first = Some(HeaderFooter { text: "first".into(), ..Default::default() });
        assert_eq!(setup.effective_header_footer_for_page(1, true).header.text, "first");
        assert_eq!(setup.effective_header_footer_for_page(2, false).header.text, "even");
        setup.title_page = false;
        assert_eq!(setup.effective_header_footer_for_page(1, true).header.text, "default");
        let encoded = serde_json::to_string(&setup).unwrap();
        assert!(encoded.contains("header_first"));
        assert!(serde_json::from_str::<PageSetup>(&encoded).unwrap().header_first.is_some());
        assert!(!serde_json::to_string(&PageSetup::default()).unwrap().contains("header_first"));
    }

    #[test]
    fn custom_paper_is_optional_validated_and_twip_based() {
        let mut custom = PageSetup::default();
        custom.custom_paper_mm = Some((210.02, 297.02));
        let json = serde_json::to_string(&custom).unwrap();
        assert!(json.contains("custom_paper_mm"));
        assert_eq!(serde_json::from_str::<PageSetup>(&json).unwrap(), custom);
        assert!(!serde_json::to_string(&PageSetup::default()).unwrap().contains("custom_paper_mm"));
        assert_eq!(serde_json::from_str::<PageSetup>("{}").unwrap().custom_paper_mm, None);
        assert!(serde_json::from_str::<PageSetup>(r#"{"custom_paper_mm":[0,200]}"#).is_err());
        assert!(custom.summary().contains("自定义"));
        assert_eq!(custom.sect_pr().pg_w, 11907);
        assert_eq!(custom.sect_pr().pg_h, 16839);

        custom.portrait = false;
        assert_eq!(custom.sect_pr().pg_w, 16839);
        assert_eq!(custom.sect_pr().pg_h, 11907);
        assert_eq!(custom.size_mm(), (297.02, 210.02));

        for dimensions in [Some((0., 200.)), Some((f32::NAN, 200.)), Some((200., f32::INFINITY)), Some((f32::MAX, 200.))] {
            let mut invalid = PageSetup::default();
            invalid.custom_paper_mm = dimensions;
            assert!(invalid.validate_paper_size().is_err());
        }
    }

    #[test]
    fn custom_paper_larger_than_word_ui_limit_fits_twips_representation() {
        let mut setup = PageSetup::default();
        setup.custom_paper_mm = Some((600., 900.));
        assert!(setup.validate_paper_size().is_ok());
        assert_eq!(setup.sect_pr().pg_w, px_to_twips(mm_to_px(600.)));
        assert_eq!(setup.sect_pr().pg_h, px_to_twips(mm_to_px(900.)));
        assert!(setup.sect_pr().pg_w > 31_680);
    }

    #[test]
    fn default_is_the_stock_setup() {
        let mut p = PageSetup::default();
        assert!(p.is_word_default());
        p.margins = Margins::narrow();
        assert!(!p.is_word_default());
    }
}
