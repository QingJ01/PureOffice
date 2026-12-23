//! The suite's Fluent-style chrome tokens: neutral surfaces of the title
//! bar, Ribbon and status bar, and each component's accent. Document
//! content keeps using `Theme::*`; these are only for the shell around it.

use gpui::*;
use pureoffice_opc::Family;

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

/// The Fluent 2 neutral ramp, light and dark: [light, dark]. Dark values
/// are the ramp's grey counterparts (window 0x1F1F1F, card 0x2D2D2D).
fn pair(light: u32, dark: u32) -> Hsla {
    hex(if crate::theme::dark() { dark } else { light })
}

/// The window behind the Ribbon card and the document canvas.
pub fn window_bg() -> Hsla {
    pair(0xF3F3F3, 0x1F1F1F)
}
/// Ribbon card, menus, status bar.
pub fn surface() -> Hsla {
    pair(0xFFFFFF, 0x2D2D2D)
}
pub fn hover() -> Hsla {
    pair(0xF0F0F0, 0x383838)
}
pub fn pressed() -> Hsla {
    pair(0xE0E0E0, 0x4D4D4D)
}
/// A toggled-on command (bold while the caret is in bold text).
pub fn checked() -> Hsla {
    pair(0xE6E6E6, 0x454545)
}
pub fn divider() -> Hsla {
    pair(0xE1E1E1, 0x3D3D3D)
}
pub fn stroke() -> Hsla {
    pair(0xD1D1D1, 0x4D4D4D)
}
pub fn text() -> Hsla {
    pair(0x242424, 0xFFFFFF)
}
pub fn text_secondary() -> Hsla {
    pair(0x616161, 0xADADAD)
}
pub fn text_disabled() -> Hsla {
    pair(0xBDBDBD, 0x5C5C5C)
}

/// Each component's accent: title bar band, selected Ribbon tab, tab glyph.
/// The dark set is brightened a step so accents read on dark chrome.
pub fn accent(f: Family) -> Hsla {
    if crate::theme::dark() {
        return hex(match f {
            Family::Writer => 0x5B90E8,
            Family::Sheet => 0x3CA96A,
            Family::Slides => 0xE8805B,
            Family::Pdf => 0xE45760,
            Family::Markdown => 0x8F83E8,
        });
    }
    hex(match f {
        Family::Writer => 0x2B6CD8,
        Family::Sheet => 0x1E8A4C,
        Family::Slides => 0xD2552A,
        Family::Pdf => 0xC8323A,
        Family::Markdown => 0x6A5ACD,
    })
}

/// The accent at low strength (selected cells, hover on accent controls).
pub fn accent_soft(f: Family) -> Hsla {
    let mut c = accent(f);
    c.a = 0.12;
    c
}

/// A Fluent icon from `assets/fluent/` (20px regular set).
pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg().path(SharedString::from(format!("fluent/{name}.svg"))).size(px(size)).flex_none().text_color(color)
}

/// 标题 n's icon (H1–H6).
pub fn heading_icon(level: u8) -> &'static str {
    match level { 2 => "text_header_2", 3 => "text_header_3", 4 => "text_header_4", 5 => "text_header_5", 6 => "text_header_6", _ => "text_header_1" }
}

/// Component names the UI shows (never the Microsoft product names).
pub fn family_name(f: Family) -> &'static str {
    match f {
        Family::Writer => crate::settings::tr("文字", "Document"),
        Family::Sheet => crate::settings::tr("表格", "Spreadsheet"),
        Family::Slides => crate::settings::tr("演示", "Presentation"),
        Family::Pdf => "PDF",
        Family::Markdown => "Markdown",
    }
}
