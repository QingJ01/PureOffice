//! 另存为 Excel 97–2003 (.xls, BIFF8). Writes every sheet's values
//! (numbers, text, booleans), formulas compiled to BIFF8 tokens with their
//! cached results (ones [`crate::xls_formula`] cannot express are written
//! as values), bold /
//! italic / size, built-in and custom number formats, column widths, frozen
//! panes and merged ranges, in the record sequence Excel 97 itself writes.

use crate::Workbook;
use ironcalc::base::cell::CellValue;
use ironcalc::base::types::{Alignment, Border, BorderItem, BorderStyle, Color, Fill, Font, HorizontalAlignment, Style, Theme, VerticalAlignment};
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn rec(out: &mut Vec<u8>, ty: u16, data: &[u8]) {
    // Records over 8224 bytes continue in CONTINUE records.
    let mut chunks = data.chunks(8224);
    let first = chunks.next().unwrap_or(&[]);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&(first.len() as u16).to_le_bytes());
    out.extend_from_slice(first);
    for c in chunks {
        out.extend_from_slice(&0x003Cu16.to_le_bytes());
        out.extend_from_slice(&(c.len() as u16).to_le_bytes());
        out.extend_from_slice(c);
    }
}

/// XLUnicodeString with a 16-bit length, always UTF-16 (flag 1).
fn ustr16(s: &str) -> Vec<u8> {
    let u: Vec<u16> = s.encode_utf16().collect();
    let mut v = (u.len() as u16).to_le_bytes().to_vec();
    v.push(1);
    u.iter().for_each(|c| v.extend_from_slice(&c.to_le_bytes()));
    v
}

/// ShortXLUnicodeString (8-bit length).
fn ustr8(s: &str) -> Vec<u8> {
    let u: Vec<u16> = s.encode_utf16().take(255).collect();
    let mut v = vec![u.len() as u8, 1];
    u.iter().for_each(|c| v.extend_from_slice(&c.to_le_bytes()));
    v
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FontKey {
    name: String,
    family: i32,
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    /// Twips.
    height: u16,
    color: Option<u32>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct FillKey {
    pattern: u8,
    color: Option<u32>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct BorderEdgeKey {
    style: u8,
    color: Option<u32>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct BorderKey {
    left: BorderEdgeKey,
    right: BorderEdgeKey,
    top: BorderEdgeKey,
    bottom: BorderEdgeKey,
    diagonal: BorderEdgeKey,
    diagonal_up: bool,
    diagonal_down: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct XfKey {
    font: u16,
    fmt: u16,
    align: u8,
    fill: FillKey,
    border: BorderKey,
}

struct Palette {
    colors: [u32; 56],
    indices: HashMap<u32, u16>,
}

/// The shared string table, written with CONTINUE records that never split
/// a string's header (each continued string part restarts with its flag).
fn sst(strings: &[String], total: u32) -> Vec<u8> {
    let mut out = vec![];
    let mut body: Vec<u8> = vec![];
    body.extend_from_slice(&total.to_le_bytes());
    body.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    let mut ty = 0x00FCu16;
    let flush = |out: &mut Vec<u8>, ty: &mut u16, body: &mut Vec<u8>| {
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&(body.len() as u16).to_le_bytes());
        out.extend_from_slice(body);
        body.clear();
        *ty = 0x003C;
    };
    for s in strings {
        let u: Vec<u16> = s.encode_utf16().collect();
        if body.len() + 3 + 2 > 8224 {
            flush(&mut out, &mut ty, &mut body);
        }
        body.extend_from_slice(&(u.len() as u16).to_le_bytes());
        body.push(1);
        let mut rest = &u[..];
        loop {
            let room = (8224 - body.len()) / 2;
            let take = room.min(rest.len());
            rest[..take].iter().for_each(|c| body.extend_from_slice(&c.to_le_bytes()));
            rest = &rest[take..];
            if rest.is_empty() {
                break;
            }
            flush(&mut out, &mut ty, &mut body);
            body.push(1);
        }
    }
    flush(&mut out, &mut ty, &mut body);
    out
}

fn builtin_fmt(f: &str) -> Option<u16> {
    if f.is_empty() || f.eq_ignore_ascii_case("general") {
        return Some(0);
    }
    Some(match f {
        "0" => 1,
        "0.00" => 2,
        "#,##0" => 3,
        "#,##0.00" => 4,
        "0%" => 9,
        "0.00%" => 10,
        "0.00E+00" => 11,
        "@" => 49,
        _ => return None,
    })
}

fn parse_rgb(value: &str) -> Option<u32> {
    let bytes = value.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(&value[1..], 16).ok()
}

fn theme_color(theme: &Theme, index: i32) -> Option<&str> {
    Some(match index {
        0 => &theme.lt1,
        1 => &theme.dk1,
        2 => &theme.lt2,
        3 => &theme.dk2,
        4 => &theme.accent1,
        5 => &theme.accent2,
        6 => &theme.accent3,
        7 => &theme.accent4,
        8 => &theme.accent5,
        9 => &theme.accent6,
        10 => &theme.hlink,
        11 => &theme.fol_hlink,
        _ => return None,
    })
}

pub(super) fn resolved_color(color: &Color, theme: &Theme) -> Result<Option<u32>, String> {
    match color {
        Color::None => Ok(None),
        Color::Rgb(value) => parse_rgb(value)
            .map(Some)
            .ok_or_else(|| format!("invalid XLS RGB color {value:?}")),
        Color::Theme(index, tint) => {
            if !(-1.0..=1.0).contains(tint) || !tint.is_finite() {
                return Err(format!("invalid XLS theme tint {tint}"));
            }
            let base = theme_color(theme, *index).ok_or_else(|| format!("invalid XLS theme color index {index}"))?;
            if parse_rgb(base).is_none() {
                return Err(format!("invalid RGB value in XLS theme color {index}"));
            }
            let resolved = theme.resolve(*index, *tint);
            parse_rgb(&resolved)
                .map(Some)
                .ok_or_else(|| format!("invalid resolved XLS theme color {index}"))
        }
    }
}

fn font_key(font: &Font, theme: &Theme) -> Result<FontKey, String> {
    Ok(FontKey {
        name: font.name.clone(),
        family: font.family,
        bold: font.b,
        italic: font.i,
        strike: font.strike,
        underline: font.u,
        height: font.sz.checked_mul(20).and_then(|n| u16::try_from(n).ok()).unwrap_or(0),
        color: resolved_color(&font.color, theme)?,
    })
}

fn font_key_for_count(font: &Font, theme: &Theme) -> FontKey {
    font_key(font, theme).unwrap_or_else(|_| FontKey {
        name: font.name.clone(),
        family: font.family,
        bold: font.b,
        italic: font.i,
        strike: font.strike,
        underline: font.u,
        height: font.sz.checked_mul(20).and_then(|n| u16::try_from(n).ok()).unwrap_or(0),
        color: None,
    })
}

fn font_is_valid(font: &Font) -> bool {
    let units = font.name.encode_utf16().count();
    !font.name.is_empty()
        && units <= 31
        && !font.name.contains('\0')
        && (1..=409).contains(&font.sz)
        && (0..=5).contains(&font.family)
}

fn standard_fonts(base: &FontKey) -> (Vec<FontKey>, HashMap<FontKey, u16>) {
    let mut fonts = Vec::with_capacity(4);
    let mut indices = HashMap::new();
    for (bold, italic) in [(base.bold, base.italic), (true, base.italic), (base.bold, true), (true, true)] {
        let mut key = base.clone();
        key.bold = bold;
        key.italic = italic;
        let index = fonts.len() as u16;
        fonts.push(key.clone());
        indices.entry(key).or_insert(index);
    }
    (fonts, indices)
}

fn font_index(font: &FontKey, fonts: &mut Vec<FontKey>, indices: &mut HashMap<FontKey, u16>) -> u16 {
    if let Some(&index) = indices.get(font) {
        return index;
    }
    let physical = fonts.len();
    fonts.push(font.clone());
    let index = if physical < 4 { physical as u16 } else { physical as u16 + 1 };
    indices.insert(font.clone(), index);
    index
}

fn format_id(format: &str, formats: &mut Vec<(u16, String)>) -> u16 {
    builtin_fmt(format).unwrap_or_else(|| match formats.iter().find(|f| f.1 == format) {
        Some(f) => f.0,
        None => {
            let id = 164 + formats.len() as u16;
            formats.push((id, format.to_string()));
            id
        }
    })
}

fn alignment_byte(alignment: Option<&Alignment>) -> u8 {
    use HorizontalAlignment as H;
    use VerticalAlignment as V;
    let horizontal = match alignment.map(|a| &a.horizontal) {
        Some(H::Left) => 1,
        Some(H::Center) => 2,
        Some(H::Right) => 3,
        Some(H::Fill) => 4,
        Some(H::Justify) => 5,
        Some(H::CenterContinuous) => 6,
        Some(H::Distributed) => 7,
        _ => 0,
    };
    let vertical = match alignment.map(|a| &a.vertical) {
        Some(V::Top) => 0,
        Some(V::Center) => 1,
        Some(V::Bottom) | None => 2,
        Some(V::Justify) => 3,
        Some(V::Distributed) => 4,
    };
    horizontal | (vertical << 4) | if alignment.is_some_and(|a| a.wrap_text) { 0x08 } else { 0 }
}

fn fill_key(fill: &Fill, theme: &Theme) -> Result<FillKey, String> {
    let color = resolved_color(&fill.color, theme)?;
    Ok(FillKey { pattern: u8::from(color.is_some()), color })
}

pub(super) fn border_style_code(style: &BorderStyle) -> u8 {
    use BorderStyle as B;
    match style {
        B::Thin => 1,
        B::Medium => 2,
        B::Dotted => 4,
        B::Thick => 5,
        B::Double => 6,
        B::MediumDashed => 8,
        B::MediumDashDot => 10,
        B::MediumDashDotDot => 12,
        B::SlantDashDot => 13,
    }
}

fn border_edge_key(item: Option<&BorderItem>, theme: &Theme) -> Result<BorderEdgeKey, String> {
    item.map_or(Ok(BorderEdgeKey::default()), |item| {
        Ok(BorderEdgeKey { style: border_style_code(&item.style), color: resolved_color(&item.color, theme)? })
    })
}

fn border_key(border: &Border, theme: &Theme) -> Result<BorderKey, String> {
    Ok(BorderKey {
        left: border_edge_key(border.left.as_ref(), theme)?,
        right: border_edge_key(border.right.as_ref(), theme)?,
        top: border_edge_key(border.top.as_ref(), theme)?,
        bottom: border_edge_key(border.bottom.as_ref(), theme)?,
        diagonal: border_edge_key(border.diagonal.as_ref(), theme)?,
        diagonal_up: border.diagonal_up,
        diagonal_down: border.diagonal_down,
    })
}

fn xf_key(font: u16, fmt: u16, align: u8, fill: &Fill, border: &Border, theme: &Theme) -> Result<XfKey, String> {
    Ok(XfKey { font, fmt, align, fill: fill_key(fill, theme)?, border: border_key(border, theme)? })
}

fn effective_style_indices(w: &Workbook) -> BTreeSet<i32> {
    let mut indices = BTreeSet::from([0]);
    let workbook = &w.model.get_model().workbook;
    for (sheet_index, sheet) in workbook.worksheets.iter().enumerate() {
        for (_, _, cell) in sheet.sheet_data.cells() {
            indices.insert(cell.get_style());
        }
        let (used_rows, used_cols) = w.used(sheet_index as u32);
        if used_rows <= 0 || used_cols <= 0 {
            continue;
        }
        for row in &sheet.rows {
            if row.custom_format && (1..=used_rows).contains(&row.r) {
                indices.insert(row.s);
            }
        }
        for column in &sheet.cols {
            if column.min <= used_cols && column.max >= 1 && let Some(style) = column.style {
                indices.insert(style);
            }
        }
    }
    indices
}

fn palette_index(palette: &Palette, color: u32) -> Result<u16, crate::Error> {
    palette.indices.get(&color).copied().ok_or_else(|| crate::Error::Corrupt("XLS color is missing from the palette".into()))
}

fn build_palette(w: &Workbook) -> Result<Palette, String> {
    let workbook = &w.model.get_model().workbook;
    let styles = &workbook.styles;
    let mut colors = BTreeSet::new();
    for style_index in effective_style_indices(w) {
        let ix = usize::try_from(style_index).map_err(|_| "invalid effective XLS style index".to_string())?;
        let xf = styles.cell_xfs.get(ix).ok_or_else(|| "missing effective XLS cell XF".to_string())?;
        let font = usize::try_from(xf.font_id).ok().and_then(|i| styles.fonts.get(i)).ok_or_else(|| "missing effective XLS font".to_string())?;
        let fill = usize::try_from(xf.fill_id).ok().and_then(|i| styles.fills.get(i)).ok_or_else(|| "missing effective XLS fill".to_string())?;
        let border = usize::try_from(xf.border_id).ok().and_then(|i| styles.borders.get(i)).ok_or_else(|| "missing effective XLS border".to_string())?;
        if let Some(rgb) = resolved_color(&font.color, &workbook.theme)? { colors.insert(rgb); }
        if let Some(rgb) = resolved_color(&fill.color, &workbook.theme)? { colors.insert(rgb); }
        for item in [&border.left, &border.right, &border.top, &border.bottom, &border.diagonal].into_iter().flatten() {
            if let Some(rgb) = resolved_color(&item.color, &workbook.theme)? { colors.insert(rgb); }
        }
    }
    for color in crate::xls_rules::colors(w) {if let Some(rgb)=resolved_color(&color,&workbook.theme)? {colors.insert(rgb);}}
    if colors.len() > 56 {
        return Err(format!("XLS supports at most 56 distinct resolved colors; found {}", colors.len()));
    }
    let mut entries = [0u32; 56];
    let mut indices = HashMap::with_capacity(colors.len());
    for (offset, rgb) in colors.into_iter().enumerate() {
        entries[offset] = rgb;
        indices.insert(rgb, 8 + offset as u16);
    }
    Ok(Palette { colors: entries, indices })
}

pub(crate) fn xls_color_compatibility(w: &Workbook) -> Result<(), String> {
    build_palette(w).map(|_| ())
}

pub(crate) fn xls_font_compatibility(w: &Workbook) -> (bool, usize) {
    let workbook = &w.model.get_model().workbook;
    let styles = &workbook.styles;
    let Some(default_font) = styles
        .cell_xfs
        .first()
        .and_then(|xf| usize::try_from(xf.font_id).ok())
        .and_then(|i| styles.fonts.get(i))
        .cloned()
    else {
        return (false, 4);
    };
    let mut valid = font_is_valid(&default_font);
    let (mut fonts, mut indices) = standard_fonts(&font_key_for_count(&default_font, &workbook.theme));
    for index in effective_style_indices(w) {
        let Some(font) = usize::try_from(index)
            .ok()
            .and_then(|i| styles.cell_xfs.get(i))
            .and_then(|xf| usize::try_from(xf.font_id).ok().and_then(|i| styles.fonts.get(i)))
        else {
            valid = false;
            continue;
        };
        valid &= font_is_valid(font);
        font_index(&font_key_for_count(font, &workbook.theme), &mut fonts, &mut indices);
        if fonts.len() > 1022 {
            return (valid, fonts.len());
        }
    }
    (valid, fonts.len())
}

fn style_for_xf(styles: &crate::calc::types::Styles, index: usize) -> Option<Style> {
    let xf = styles.cell_xfs.get(index)?;
    Some(Style {
        alignment: xf.alignment.clone(),
        num_fmt: crate::calc::number_format::get_num_fmt(xf.num_fmt_id, &styles.num_fmts),
        fill: styles.fills.get(usize::try_from(xf.fill_id).ok()?)?.clone(),
        font: styles.fonts.get(usize::try_from(xf.font_id).ok()?)?.clone(),
        border: styles.borders.get(usize::try_from(xf.border_id).ok()?)?.clone(),
        quote_prefix: xf.quote_prefix,
    })
}

fn icv(palette: &Palette, color: Option<u32>, none: u16) -> Result<u16, crate::Error> {
    color.map_or(Ok(none), |rgb| palette_index(palette, rgb))
}

fn border_icv(palette: &Palette, edge: BorderEdgeKey) -> Result<u16, crate::Error> {
    if edge.style == 0 { Ok(0) } else { icv(palette, edge.color, 64) }
}

fn xf_record(key: XfKey, style: bool, palette: &Palette) -> Result<Vec<u8>, crate::Error> {
    let mut bd = u32::from(key.border.left.style)
        | (u32::from(key.border.right.style) << 4)
        | (u32::from(key.border.top.style) << 8)
        | (u32::from(key.border.bottom.style) << 12)
        | (u32::from(border_icv(palette, key.border.left)?) << 16)
        | (u32::from(border_icv(palette, key.border.right)?) << 23);
    if key.border.diagonal_down { bd |= 1 << 30; }
    if key.border.diagonal_up { bd |= 1 << 31; }
    let fl = u32::from(border_icv(palette, key.border.top)?)
        | (u32::from(border_icv(palette, key.border.bottom)?) << 7)
        | (u32::from(border_icv(palette, key.border.diagonal)?) << 14)
        | (u32::from(key.border.diagonal.style) << 21)
        | (u32::from(key.fill.pattern) << 26);
    let fore = if key.fill.pattern == 0 { 64 } else { icv(palette, key.fill.color, 64)? };
    let colors = fore | (65u16 << 7);
    let mut v = Vec::with_capacity(20);
    v.extend_from_slice(&key.font.to_le_bytes());
    v.extend_from_slice(&key.fmt.to_le_bytes());
    v.extend_from_slice(&(if style { 0xFFF5u16 } else { 0x0001 }).to_le_bytes());
    v.extend_from_slice(&[key.align, 0, 0, if style { 0 } else { 0xFC }]);
    v.extend_from_slice(&bd.to_le_bytes());
    v.extend_from_slice(&fl.to_le_bytes());
    v.extend_from_slice(&colors.to_le_bytes());
    Ok(v)
}

pub fn export(w: &Workbook) -> Result<Vec<u8>, crate::Error> {
    let m = &w.model;
    let names = w.sheet_names();
    let first_visible = w.visible_sheets().first().copied().unwrap_or(0) as u16;
    let defined=crate::xls_names::plan(w);let name_indexes=defined.indexes();
    if defined.invalid {return Err(crate::Error::Corrupt("Invalid XLS defined name".into()));}
    let workbook = &m.get_model().workbook;
    let styles = &workbook.styles;
    let palette = build_palette(w).map_err(|e| crate::Error::Corrupt(format!("XLS color palette: {e}")))?;
    let (valid_fonts, font_count) = xls_font_compatibility(w);
    if !valid_fonts || font_count > 1022 {
        return Err(crate::Error::Corrupt("XLS effective fonts exceed the supported FONT table limits".into()));
    }
    let default_style = style_for_xf(styles, 0).ok_or_else(|| crate::Error::Corrupt("missing default XLS cell XF components".into()))?;
    let default_font_key = font_key(&default_style.font, &workbook.theme).map_err(crate::Error::Corrupt)?;
    let (mut fonts, mut font_ix) = standard_fonts(&default_font_key);
    let mut formats: Vec<(u16, String)> = vec![];
    let default_fmt = format_id(&default_style.num_fmt, &mut formats);
    let default_align = alignment_byte(default_style.alignment.as_ref());
    let default_font_ix = font_index(&default_font_key, &mut fonts, &mut font_ix);
    let default_xf_key = xf_key(default_font_ix, default_fmt, default_align, &default_style.fill, &default_style.border, &workbook.theme).map_err(crate::Error::Corrupt)?;
    let mut xfs: Vec<XfKey> = vec![default_xf_key];
    let mut xf_ix: HashMap<XfKey, u16> = HashMap::new();
    xf_ix.insert(default_xf_key, 15);
    let mut strings: Vec<String> = vec![];
    let mut string_ix: HashMap<String, u32> = HashMap::new();
    let mut total_strings = 0u32;
    // Sheet bodies first (they decide the fonts, formats and strings).
    let mut sheets: Vec<Vec<u8>> = vec![];
    let mut has_weeknum=false;
    for (si, _) in names.iter().enumerate() {
        let sheet = si as u32;
        let merges = m.get_merged_cells(sheet).map_err(crate::Error::Corrupt)?;
        let (used_rows, used_cols) = w.used(sheet);
        let (mut rows, mut cols) = (used_rows, used_cols);
        for g in &merges {
            if g.row<1 || g.column<1 || g.height<1 || g.width<1 || g.row.checked_add(g.height-1).is_none_or(|r|r>65536) || g.column.checked_add(g.width-1).is_none_or(|c|c>256) {
                return Err(crate::Error::Corrupt("Merged range exceeds XLS bounds; save as .xlsx".into()));
            }
            rows=rows.max(g.last_row()); cols=cols.max(g.last_column());
        }
        let mut body = vec![];
        let mut cells = vec![];
        let mut row_spans: BTreeMap<i32, (u16, u16)> = BTreeMap::new();
        for r in 1..=used_rows {
            for c in 1..=used_cols {
                let v = m.get_model().get_cell_value_by_index(sheet, r, c).unwrap_or(CellValue::None);
                let style_index = m.get_model().get_cell_style_index(sheet, r, c).unwrap_or(0);
                let content = w.content_in_ranges(sheet, r, c);
                let formula = w.has_formula(sheet, r, c);
                if matches!(v, CellValue::None) && style_index == 0 && !formula {
                    continue;
                }
                let style = if merges.iter().any(|g|g.intersects(r,c,1,1)) {
                    m.get_model().get_style_for_cell(sheet,r,c)
                } else {m.get_cell_style(sheet,r,c)}.map_err(crate::Error::Corrupt)?;
                let font = font_index(&font_key(&style.font, &workbook.theme).map_err(crate::Error::Corrupt)?, &mut fonts, &mut font_ix);
                let fmt = format_id(&style.num_fmt, &mut formats);
                let align = alignment_byte(style.alignment.as_ref());
                let key = xf_key(font, fmt, align, &style.fill, &style.border, &workbook.theme).map_err(crate::Error::Corrupt)?;
                let xf = if key == default_xf_key {
                    15
                } else {
                    *xf_ix.entry(key).or_insert_with(|| {
                        xfs.push(key);
                        15 + xfs.len() as u16 - 1
                    })
                };
                let (rw, col) = ((r - 1) as u16, (c - 1) as u16);
                row_spans.entry(r).and_modify(|span| span.1 = col + 1).or_insert((col, col + 1));
                let mut head = vec![];
                head.extend_from_slice(&rw.to_le_bytes());
                head.extend_from_slice(&col.to_le_bytes());
                head.extend_from_slice(&xf.to_le_bytes());
                if let Some(rgce) = formula.then(|| crate::xls_formula::compile_with_names(&content,&names,&name_indexes,si)).flatten() {
                    has_weeknum|=crate::xls_formula::uses_weeknum(&content);
                    // FORMULA: cached result, fAlwaysCalc | fCalcOnLoad, then the tokens.
                    let mut f = head;
                    let mut string = None;
                    match &v {
                        CellValue::Number(n) => f.extend_from_slice(&n.to_le_bytes()),
                        CellValue::String(s) => {
                            f.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0xFF, 0xFF]);
                            string = Some(ustr16(s));
                        }
                        CellValue::Boolean(b) => f.extend_from_slice(&[1, 0, *b as u8, 0, 0, 0, 0xFF, 0xFF]),
                        CellValue::None => f.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0xFF, 0xFF]),
                    }
                    f.extend_from_slice(&0x0003u16.to_le_bytes());
                    f.extend_from_slice(&0u32.to_le_bytes());
                    f.extend_from_slice(&(rgce.len() as u16).to_le_bytes());
                    f.extend_from_slice(&rgce);
                    cells.push((0x0006, f));
                    if let Some(st) = string {
                        cells.push((0x0207, st));
                    }
                    continue;
                }
                match v {
                    CellValue::Number(n) => {
                        head.extend_from_slice(&n.to_le_bytes());
                        cells.push((0x0203u16, head));
                    }
                    CellValue::String(s) => {
                        total_strings += 1;
                        let i = *string_ix.entry(s.clone()).or_insert_with(|| {
                            strings.push(s);
                            strings.len() as u32 - 1
                        });
                        head.extend_from_slice(&i.to_le_bytes());
                        cells.push((0x00FD, head));
                    }
                    CellValue::Boolean(b) => {
                        head.extend_from_slice(&[b as u8, 0]);
                        cells.push((0x0205, head));
                    }
                    CellValue::None => cells.push((0x0201, head)),
                }
            }
        }
        // BOF (worksheet), DIMENSIONS, column widths, cells, WINDOW2, panes, merges, EOF.
        rec(&mut body, 0x0809, &[0x00, 0x06, 0x10, 0x00, 0xBB, 0x0D, 0xCC, 0x07, 0, 0, 0, 0, 0x06, 0x00, 0x00, 0x00]);
        let mut dim = vec![];
        dim.extend_from_slice(&0u32.to_le_bytes());
        dim.extend_from_slice(&(rows.max(0) as u32).to_le_bytes());
        dim.extend_from_slice(&0u16.to_le_bytes());
        dim.extend_from_slice(&(cols.max(0) as u16).to_le_bytes());
        dim.extend_from_slice(&0u16.to_le_bytes());
        rec(&mut body, 0x0200, &dim);
        for (id,data) in crate::xls_rules::filter_records(w,si as u32).0 {rec(&mut body,id,&data);}
        for c in 1..=cols.max(1) {
            let px = m.get_column_width(sheet, c).unwrap_or(90.);
            if (px - 90.).abs() > 0.5 {
                let mut ci = vec![];
                let col = (c - 1) as u16;
                ci.extend_from_slice(&col.to_le_bytes());
                ci.extend_from_slice(&col.to_le_bytes());
                // Width in 1/256 of a character (IronCalc: 9 px per character).
                ci.extend_from_slice(&(((px / 9.) * 256.) as u16).to_le_bytes());
                ci.extend_from_slice(&15u16.to_le_bytes());
                ci.extend_from_slice(&0u16.to_le_bytes());
                ci.extend_from_slice(&0u16.to_le_bytes());
                rec(&mut body, 0x007D, &ci);
            }
        }
        let row_metadata: HashMap<_, _> = workbook.worksheets[si].rows.iter().map(|row| (row.r, row)).collect();
        for row in row_metadata.values().filter(|row| (row.custom_height || row.hidden) && (1..=65536).contains(&row.r)) {
            row_spans.entry(row.r).or_insert((0, 0));
        }
        for (row, (first, last)) in row_spans {
            let metadata = row_metadata.get(&row);
            let height = metadata.map_or_else(|| m.get_row_height(sheet, row).unwrap_or(25.) / crate::calc::ROW_HEIGHT_FACTOR, |r| r.height);
            let hidden = metadata.is_some_and(|r| r.hidden) || height == 0.;
            let twips = ((if height == 0. { 16. } else { height }) * 20.).round().clamp(2., 8192.) as u16;
            let mut record = vec![];
            for value in [(row - 1) as u16, first, last, twips, 0, 0] {
                record.extend_from_slice(&value.to_le_bytes());
            }
            let flags = (if hidden { 0x20 } else { 0 }) | if metadata.is_some_and(|r| r.custom_height) { 0x40 } else { 0 };
            record.extend_from_slice(&[flags, 1, 15, 0]);
            rec(&mut body, 0x0208, &record);
        }
        for (ty, data) in cells {
            rec(&mut body, ty, &data);
        }
        let fr = m.get_frozen_rows_count(sheet).unwrap_or(0).max(0) as u16;
        let fc = m.get_frozen_columns_count(sheet).unwrap_or(0).max(0) as u16;
        let grid = if m.get_show_grid_lines(sheet).unwrap_or(true) { 0x0002 } else { 0 };
        let mut grbit: u16 = 0x0004 | 0x0010 | 0x0020 | 0x0080 | grid;
        if fr > 0 || fc > 0 {
            grbit |= 0x0008 | 0x0100;
        }
        if si as u16 == first_visible {
            grbit |= 0x0200 | 0x0400;
        }
        let mut w2 = vec![];
        w2.extend_from_slice(&grbit.to_le_bytes());
        w2.extend_from_slice(&[0, 0, 0, 0, 0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        rec(&mut body, 0x023E, &w2);
        if fr > 0 || fc > 0 {
            let mut p = vec![];
            p.extend_from_slice(&fc.to_le_bytes());
            p.extend_from_slice(&fr.to_le_bytes());
            p.extend_from_slice(&fr.to_le_bytes());
            p.extend_from_slice(&fc.to_le_bytes());
            p.extend_from_slice(&[if fr > 0 && fc > 0 { 0 } else if fr > 0 { 2 } else { 1 }, 0]);
            rec(&mut body, 0x0041, &p);
        }
        for chunk in merges.chunks(1026) {
            let mut mc = (chunk.len() as u16).to_le_bytes().to_vec();
            for g in chunk {
                // Ref8: first row, last row, first column, last column (0-based).
                for v in [g.row - 1, g.row + g.height - 2, g.column - 1, g.column + g.width - 2] {
                    mc.extend_from_slice(&(v as u16).to_le_bytes());
                }
            }
            rec(&mut body, 0x00E5, &mc);
        }
        for (id,data) in crate::xls_rules::cf_records(w,si as u32,|color|resolved_color(color,&workbook.theme).ok().flatten().and_then(|rgb|palette.indices.get(&rgb).copied())) {rec(&mut body,id,&data);}
        rec(&mut body, 0x000A, &[]);
        sheets.push(body);
    }
    // Workbook globals.
    let mut g = vec![];
    rec(&mut g, 0x0809, &[0x00, 0x06, 0x05, 0x00, 0xBB, 0x0D, 0xCC, 0x07, 0, 0, 0, 0, 0x06, 0x00, 0x00, 0x00]);
    rec(&mut g, 0x00E1, &[0xB0, 0x04]);
    rec(&mut g, 0x00C1, &[0, 0]);
    rec(&mut g, 0x00E2, &[]);
    let mut wa = ustr16("PureOffice");
    wa.resize(112, b' ');
    rec(&mut g, 0x005C, &wa);
    rec(&mut g, 0x0042, &[0xB0, 0x04]);
    rec(&mut g, 0x0161, &[0, 0]);
    let tab: Vec<u8> = (1..=names.len() as u16).flat_map(|i| i.to_le_bytes()).collect();
    rec(&mut g, 0x013D, &tab);
    rec(&mut g, 0x009C, &[0x0E, 0]);
    for ty in [0x0019u16, 0x0012, 0x0013, 0x01AF, 0x01BC, 0x0040, 0x008D] {
        rec(&mut g, ty, &[0, 0]);
    }
    // WINDOW1: the active / first shown tab must be a visible sheet.
    let mut window1 = vec![0x68, 0x01, 0x0E, 0x01, 0x5C, 0x3A, 0xBE, 0x23, 0x38, 0];
    window1.extend_from_slice(&first_visible.to_le_bytes());
    window1.extend_from_slice(&first_visible.to_le_bytes());
    window1.extend_from_slice(&[0x01, 0, 0x58, 0x02]);
    rec(&mut g, 0x003D, &window1);
    rec(&mut g, 0x0022, &[0, 0]);
    rec(&mut g, 0x000E, &[1, 0]);
    rec(&mut g, 0x01B7, &[0, 0]);
    rec(&mut g, 0x00DA, &[0, 0]);
    let font_rec = |f: &FontKey| -> Result<Vec<u8>, crate::Error> {
        let mut v = vec![];
        v.extend_from_slice(&f.height.to_le_bytes());
        let grbit: u16 = (if f.italic { 0x02 } else { 0 })
            | (if f.underline { 0x04 } else { 0 })
            | (if f.strike { 0x08 } else { 0 });
        v.extend_from_slice(&grbit.to_le_bytes());
        v.extend_from_slice(&icv(&palette, f.color, 0x7FFF)?.to_le_bytes());
        v.extend_from_slice(&(if f.bold { 700u16 } else { 400 }).to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&[if f.underline { 1 } else { 0 }, f.family as u8, 1, 0]);
        let name: Vec<u16> = f.name.encode_utf16().collect();
        v.push(name.len() as u8);
        v.push(1);
        name.iter().for_each(|c| v.extend_from_slice(&c.to_le_bytes()));
        Ok(v)
    };
    for f in &fonts {
        rec(&mut g, 0x0031, &font_rec(f)?);
    }
    for (id, s) in &formats {
        let mut v = id.to_le_bytes().to_vec();
        v.extend_from_slice(&ustr16(s));
        rec(&mut g, 0x041E, &v);
    }
    for _ in 0..15 {
        rec(&mut g, 0x00E0, &xf_record(default_xf_key, true, &palette)?);
    }
    for k in &xfs {
        rec(&mut g, 0x00E0, &xf_record(*k, false, &palette)?);
    }
    let mut pal = 56u16.to_le_bytes().to_vec();
    for rgb in palette.colors {
        pal.extend_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 0]);
    }
    rec(&mut g, 0x0293, &[0x00, 0x80, 0x00, 0xFF]);
    rec(&mut g, 0x0092, &pal);
    rec(&mut g, 0x0160, &[1, 0]);
    // BOUNDSHEET offsets are filled in once the globals' length is known.
    let bs_at: Vec<usize> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let at = g.len() + 4;
            // hsState: 1 = hidden (very hidden is kept as hidden).
            let mut v = vec![0, 0, 0, 0, u8::from(!w.sheet_visible(i as u32)), 0];
            v.extend_from_slice(&ustr8(n));
            rec(&mut g, 0x0085, &v);
            at
        })
        .collect();
    rec(&mut g, 0x008C, &[1, 0, 86, 0]);
    // SUPBOOK (this workbook) and one EXTERNSHEET entry per sheet: the
    // indexes other-sheet references in formulas point at.
    let mut sb = (names.len() as u16).to_le_bytes().to_vec();
    sb.extend_from_slice(&[0x01, 0x04]);
    rec(&mut g, 0x01AE, &sb);
    if has_weeknum {
        let mut addin=(1u16).to_le_bytes().to_vec();
        addin.extend_from_slice(&0x3A01u16.to_le_bytes());
        rec(&mut g,0x01AE,&addin);
        let mut external_name=vec![0,0,0,0,0,0,7,1];
        for c in "WEEKNUM".encode_utf16() {external_name.extend_from_slice(&c.to_le_bytes());}
        external_name.extend_from_slice(&0u16.to_le_bytes());
        rec(&mut g,0x0023,&external_name);
    }
    let mut es = ((names.len()+usize::from(has_weeknum)) as u16).to_le_bytes().to_vec();
    for i in 0..names.len() as u16 {
        es.extend_from_slice(&0u16.to_le_bytes());
        es.extend_from_slice(&i.to_le_bytes());
        es.extend_from_slice(&i.to_le_bytes());
    }
    if has_weeknum {
        es.extend_from_slice(&1u16.to_le_bytes());
        es.extend_from_slice(&(-2i16).to_le_bytes());
        es.extend_from_slice(&(-2i16).to_le_bytes());
    }
    rec(&mut g, 0x0017, &es);
    for data in defined.records() {rec(&mut g,0x0018,&data);}
    g.extend_from_slice(&sst(&strings, total_strings));
    rec(&mut g, 0x000A, &[]);
    let mut pos = g.len() as u32;
    for (i, at) in bs_at.iter().enumerate() {
        g[*at..*at + 4].copy_from_slice(&pos.to_le_bytes());
        pos += sheets[i].len() as u32;
    }
    let mut stream = g;
    for s in sheets {
        stream.extend_from_slice(&s);
    }
    let mut c = cfb::CompoundFile::create_with_version(cfb::Version::V3, std::io::Cursor::new(vec![])).map_err(|e| crate::Error::Corrupt(e.to_string()))?;
    {
        use std::io::Write;
        let mut s = c.create_stream("/Workbook").map_err(|e| crate::Error::Corrupt(e.to_string()))?;
        s.write_all(&stream).map_err(|e| crate::Error::Corrupt(e.to_string()))?;
    }
    c.flush().map_err(|e| crate::Error::Corrupt(e.to_string()))?;
    Ok(c.into_inner().into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    fn merged_records(bytes:&[u8]) -> Vec<(u16,Vec<u8>)> {
        let c=pureoffice_opc::cfb_read::Cfb::open(bytes).unwrap(); let stream=c.stream("Workbook").unwrap();
        let mut p=0; let mut out=vec![];
        while p+4<=stream.len() {
            let id=u16::from_le_bytes(stream[p..p+2].try_into().unwrap());
            let len=u16::from_le_bytes(stream[p+2..p+4].try_into().unwrap()) as usize;
            out.push((id,stream[p+4..p+4+len].to_vec())); p+=4+len;
        }
        out
    }

    fn merge_shapes(w:&Workbook,sheet:u32) -> Vec<(i32,i32,i32,i32)> {
        w.model.get_merged_cells(sheet).unwrap().iter().map(|m|(m.row,m.column,m.height,m.width)).collect()
    }

    #[test]
    fn merged_borders_diagonals_and_values_survive_two_xls_passes_then_xlsx() {
        use crate::calc::expressions::types::Area;
        let mut w=Workbook::new("merged");
        w.model.set_user_input(0,1,1,"4").unwrap(); w.model.set_user_input(0,1,3,"=A1+3").unwrap();
        for (row,col,height,width,up,text) in [(9,1,2,2,true,"MERGE UP"),(2,4,2,3,false,"MERGE DOWN")] {
            w.model.set_user_input(0,row,col,text).unwrap();
            let mut st=Style::default(); st.font.color=Color::Rgb("#113355".into()); st.fill.color=Color::Rgb("#EECCAA".into());
            let edge=Some(BorderItem {style:BorderStyle::Thick,color:Color::Rgb("#AA2244".into())});
            st.border=Border {top:edge.clone(),bottom:edge.clone(),left:edge.clone(),right:edge.clone(),diagonal:Some(BorderItem {style:BorderStyle::Double,color:Color::Rgb("#005599".into())}),diagonal_up:up,diagonal_down:!up};
            w.model.set_selected_cell(row,col).unwrap(); w.model.on_paste_styles(&[vec![st]]).unwrap();
            w.model.merge_cells(&Area {sheet:0,row,column:col,height,width}).unwrap();
        }
        w.model.new_sheet().unwrap(); w.model.set_user_input(1,4,4,"SECOND").unwrap();
        w.model.set_selected_cell(4,4).unwrap(); w.model.merge_cells(&Area {sheet:1,row:4,column:4,height:2,width:2}).unwrap();
        w.model.new_sheet().unwrap(); w.model.set_selected_sheet(0).unwrap();
        let mut anchor=w.model.get_cell_style(0,9,1).unwrap(); let corner=w.model.get_cell_style(0,10,2).unwrap();
        anchor.border.right=corner.border.right; anchor.border.bottom=corner.border.bottom;
        let mut wb=w.model.get_model().workbook.clone(); let index=wb.styles.create_new_style(&anchor); wb.worksheets[0].sheet_data.cell_mut(9,1).unwrap().set_style(index);
        w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(wb,crate::LANG).unwrap()); w.model.evaluate();
        let source=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"source").unwrap();
        assert!(source.model.get_cell_style(0,9,1).unwrap().border.bottom.is_some()); assert!(source.model.get_cell_style(0,2,4).unwrap().border.bottom.is_none());
        let mut current=Workbook::open(&source.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"baseline").unwrap();
        let bytes=export(&source).unwrap(); let records=merged_records(&bytes);
        let window=records.iter().position(|r|r.0==0x023E).unwrap(); let merge=records.iter().position(|r|r.0==0x00E5).unwrap();
        assert!(records.iter().position(|r|r.0==0x0200).unwrap()<window && window<merge);
        assert_eq!(u16::from_le_bytes(records[merge].1[..2].try_into().unwrap()),2);
        let xfs:Vec<_>=records.iter().filter(|r|r.0==0x00E0).map(|r|&r.1).collect();
        for (r,c,expected) in [(9,1,0x5555),(9,2,0x0550),(10,1,0x5005),(10,2,0x5050)] {
            let cell=records.iter().find(|(id,b)|matches!(id,0x00FD|0x0201) && b.len()>=6 && u16::from_le_bytes(b[..2].try_into().unwrap())==r-1 && u16::from_le_bytes(b[2..4].try_into().unwrap())==c-1).unwrap();
            let xf=xfs[u16::from_le_bytes(cell.1[4..6].try_into().unwrap()) as usize];
            let bd=u32::from_le_bytes(xf[10..14].try_into().unwrap()); assert_eq!(bd&0xFFFF,expected); assert_eq!(bd>>30,2);
        }
        let mut calamine=calamine::open_workbook_auto_from_rs(std::io::Cursor::new(bytes)).unwrap();
        use calamine::Reader;
        calamine.worksheet_range("Sheet1").unwrap();
        let calamine::Sheets::Xls(book)=calamine else {panic!("expected XLS")};
        assert_eq!(book.merge_cells_by_sheet_id(0).unwrap().len(),2,"writer merges are readable independently");
        assert_eq!(book.merge_cells_by_sheet_id(1).unwrap().len(),1);
        for (pass,kind) in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx].into_iter().enumerate() {
            current=Workbook::open(&current.save(kind).unwrap(),kind,"merged").unwrap();
            assert_eq!(merge_shapes(&current,0),merge_shapes(&source,0),"pass {pass}");
            assert_eq!(merge_shapes(&current,1),merge_shapes(&source,1)); assert!(merge_shapes(&current,2).is_empty());
            for m in source.model.get_merged_cells(0).unwrap() {
                for r in m.row..=m.last_row() {for c in m.column..=m.last_column() {
                    let expected=source.model.get_model().get_style_for_cell(0,r,c).unwrap(); let actual=current.model.get_model().get_style_for_cell(0,r,c).unwrap();
                    assert_eq!(actual.border,expected.border,"pass {pass}, {r}:{c}"); assert_eq!(actual.fill,expected.fill); assert_eq!(actual.font.color,expected.font.color);
                    assert_eq!(current.model.get_cell_content(0,r,c).unwrap(),source.model.get_cell_content(0,r,c).unwrap());
                }}
            }
            assert_eq!(current.model.get_cell_content(0,1,3).unwrap(),"=A1+3");
            current.model.set_user_input(0,1,1,&(pass+5).to_string()).unwrap(); current.model.evaluate();
            assert_eq!(current.model.get_formatted_cell_value(0,1,3).unwrap(),(pass+8).to_string());
        }
    }

    #[test]
    fn merged_records_split_and_include_empty_boundary_ranges_in_dimensions() {
        use crate::calc::types::MergedCell;
        let mut w=Workbook::new("many merges"); let mut wb=w.model.get_model().workbook.clone();
        wb.worksheets[0].merged_cells=(0..1027).map(|i|MergedCell {row:i*2+1,column:1,height:1,width:2}).collect();
        w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(wb,crate::LANG).unwrap());
        let records=merged_records(&export(&w).unwrap());
        let merges:Vec<_>=records.iter().filter(|r|r.0==0x00E5).map(|r|u16::from_le_bytes(r.1[..2].try_into().unwrap()) as usize).collect();
        assert_eq!(merges,vec![1026,1]);
        for (_,b) in records.iter().filter(|r|r.0==0x00E5) {assert_eq!(b.len(),2+8*u16::from_le_bytes(b[..2].try_into().unwrap()) as usize); assert!(b.len()<=8224);}
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"many").unwrap(); assert_eq!(merge_shapes(&w,0).len(),1027);}
        for shape in [(65535,1,2,2),(1,255,2,2)] {
            let mut w=Workbook::new("boundary"); let mut wb=w.model.get_model().workbook.clone();
            let (row,column,height,width)=shape; wb.worksheets[0].merged_cells=vec![MergedCell {row,column,height,width}];
            w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(wb,crate::LANG).unwrap());
            let bytes=export(&w).unwrap(); let records=merged_records(&bytes); let dim=&records.iter().find(|r|r.0==0x0200).unwrap().1;
            assert_eq!(u32::from_le_bytes(dim[4..8].try_into().unwrap()),(row+height-1) as u32);
            assert_eq!(u16::from_le_bytes(dim[10..12].try_into().unwrap()),(column+width-1) as u16);
            for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"boundary").unwrap(); assert_eq!(merge_shapes(&w,0),vec![shape]);}
        }
    }

    #[test]
    fn merged_import_keeps_covered_styles_clears_values_and_skips_invalid_ranges() {
        use std::io::Write;
        let mut w=Workbook::new("raw merges"); w.model.set_user_input(0,1,1,"anchor").unwrap(); w.model.set_user_input(0,1,2,"stale").unwrap();
        let mut st=Style::default(); st.fill.color=Color::Rgb("#ABCDEF".into()); st.border.bottom=Some(BorderItem {style:BorderStyle::Thin,color:Color::Rgb("#112233".into())});
        w.model.set_selected_cell(1,2).unwrap(); w.model.on_paste_styles(&[vec![st.clone()]]).unwrap();
        let bytes=export(&w).unwrap(); let c=pureoffice_opc::cfb_read::Cfb::open(&bytes).unwrap(); let mut stream=c.stream("Workbook").unwrap(); stream.truncate(stream.len()-4);
        let mut data=6u16.to_le_bytes().to_vec();
        for range in [[0,1,0,1],[0,0,0,0],[1,2,1,2],[5,4,0,1],[0,1,256,257],[3,3,0,1]] {for v in range {data.extend_from_slice(&(v as u16).to_le_bytes());}}
        rec(&mut stream,0x00E5,&data); rec(&mut stream,0x000A,&[]);
        let mut c=cfb::CompoundFile::create_with_version(cfb::Version::V3,std::io::Cursor::new(vec![])).unwrap(); c.create_stream("/Workbook").unwrap().write_all(&stream).unwrap(); c.flush().unwrap();
        let restored=Workbook::open(&c.into_inner().into_inner(),FileKind::Xls,"raw").unwrap();
        assert_eq!(merge_shapes(&restored,0),vec![(1,1,2,2),(4,1,1,2)]);
        assert_eq!(restored.model.get_cell_content(0,1,1).unwrap(),"anchor"); assert!(restored.model.get_cell_content(0,1,2).unwrap().is_empty());
        let style=restored.model.get_cell_style(0,1,2).unwrap(); assert_eq!(style.border,st.border); assert_eq!(style.fill,st.fill);
        let mut wb=w.model.get_model().workbook.clone(); wb.worksheets[0].merged_cells=vec![crate::calc::types::MergedCell {row:65536,column:1,width:2,height:2}];
        w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(wb,crate::LANG).unwrap());
        assert!(export(&w).unwrap_err().to_string().contains("Merged range exceeds XLS bounds"));
    }

    #[test]
    fn calamine_reads_what_we_write() {
        let mut w = Workbook::new("x");
        w.model.set_user_input(0, 1, 1, "名称").unwrap();
        w.model.set_user_input(0, 1, 2, "数量").unwrap();
        w.model.set_user_input(0, 2, 1, "苹果").unwrap();
        w.model.set_user_input(0, 2, 2, "12.5").unwrap();
        w.model.set_user_input(0, 3, 2, "=B2*2").unwrap();
        w.model.set_user_input(0, 4, 1, "TRUE").unwrap();
        // A long string forces SST CONTINUE records.
        let long = "长".repeat(6000);
        w.model.set_user_input(0, 5, 1, &long).unwrap();
        w.model.new_sheet().unwrap();
        w.model.rename_sheet(1, "第二页").unwrap();
        w.model.set_user_input(1, 3, 3, "x").unwrap();
        w.model.evaluate();
        let a = w.area();
        let _ = w.model.update_range_style(&a, "font.b", "true");
        let bytes = export(&w).unwrap();
        assert_eq!(pureoffice_opc::sniff(&bytes, "xls"), FileKind::Xls);
        let r = Workbook::open(&bytes, FileKind::Xls, "x").unwrap();
        assert_eq!(r.sheet_names(), vec!["Sheet1".to_string(), "第二页".to_string()]);
        assert_eq!(r.model.get_formatted_cell_value(0, 2, 1).unwrap(), "苹果");
        assert_eq!(r.model.get_formatted_cell_value(0, 2, 2).unwrap(), "12.5");
        assert_eq!(r.model.get_formatted_cell_value(0, 3, 2).unwrap(), "25");
        assert_eq!(r.model.get_formatted_cell_value(0, 5, 1).unwrap(), long);
        assert_eq!(r.model.get_formatted_cell_value(1, 3, 3).unwrap(), "x");
    }

    #[test]
    fn formulas_survive_xls() {
        let mut w = Workbook::new("f");
        w.model.new_sheet().unwrap();
        w.model.rename_sheet(1, "数据").unwrap();
        w.model.set_user_input(1, 1, 1, "4").unwrap();
        for (r, v) in ["1", "2", "3"].iter().enumerate() {
            w.model.set_user_input(0, r as i32 + 1, 1, v).unwrap();
        }
        let cases = [
            "=SUM(A1:A3)",
            "=$A$1+A2*3",
            "=IF(A1>1,\"大\",\"小\")",
            "=ROUND(AVERAGE(A1:A3)/7,2)",
            "=数据!A1*10%",
            "=-A3^2",
            "=CONCATENATE(\"共\",COUNT(A1:A3),\"项\")",
            "=MAX(A1,A2,A3)-MIN(A1:A3)",
        ];
        for (i, f) in cases.iter().enumerate() {
            w.model.set_user_input(0, i as i32 + 1, 3, f).unwrap();
        }
        // Not expressible in BIFF8: kept as its value.
        w.model.set_user_input(0, 10, 3, "=IFERROR(1/0,7)").unwrap();
        w.model.evaluate();
        let bytes = export(&w).unwrap();
        let r = Workbook::open(&bytes, FileKind::Xls, "f").unwrap();
        for (i, f) in cases.iter().enumerate() {
            let row = i as i32 + 1;
            let got = r.model.get_cell_content(0, row, 3).unwrap();
            assert!(got.starts_with('='), "{f} came back as {got}");
            assert_eq!(r.model.get_formatted_cell_value(0, row, 3).unwrap(), w.model.get_formatted_cell_value(0, row, 3).unwrap(), "{f} → {got}");
        }
        assert_eq!(r.model.get_cell_content(0, 10, 3).unwrap(), "7");
    }

    #[test]
    fn xls_date_format_patterns_use_custom_records_and_survive_xlsx() {
        fn set_format(w:&mut Workbook,row:i32,col:i32,format:&str) {
            let mut area=w.area();area.sheet=0;area.row=row;area.column=col;area.width=1;area.height=1;
            w.model.update_range_style(&area,"num_fmt",format).unwrap();
        }
        let dates=[
            (1,"=DATE(1900,1,1)",1.0,["1/1/1900","1/1/1900","1/1/00","1900-01-01"]),
            (2,"=DATE(1900,2,29)",60.0,["2/29/1900","2/29/1900","2/29/00","1900-02-29"]),
            (3,"=DATE(2024,1,1)",45292.0,["1/1/2024","1/1/2024","1/1/24","2024-01-01"]),
        ];
        let formats=["m/d/yyyy","m/d/yyyy","m/d/yy","yyyy-mm-dd"];
        let mut w=Workbook::new("XLS date formats");
        for (row,formula,_,_) in dates {for col in 1..=4 {w.model.set_user_input(0,row,col,formula).unwrap();}}
        for (row,_,_,_) in dates {set_format(&mut w,row,2,formats[1]);set_format(&mut w,row,3,formats[2]);set_format(&mut w,row,4,formats[3]);}
        w.model.evaluate();
        let assert_cells=|book:&Workbook| {
            for (row,formula,value,displays) in dates {
                for (i,format) in formats.iter().enumerate() {
                    let col=i as i32+1;
                    assert_eq!(book.model.get_cell_content(0,row,col).unwrap(),formula);
                    assert_eq!(book.model.get_model().get_cell_value_by_index(0,row,col).unwrap(),CellValue::Number(value));
                    assert_eq!(book.model.get_cell_style(0,row,col).unwrap().num_fmt,*format);
                    assert_eq!(book.model.get_formatted_cell_value(0,row,col).unwrap(),displays[i]);
                }
            }
        };
        assert_cells(&w);
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.formulas"));
        let bytes=w.save(FileKind::Xls).unwrap();
        let records=merged_records(&bytes);
        let format_records:Vec<_>=records.iter().filter(|r|r.0==0x041E).collect();
        let custom_formats=["m/d/yyyy","m/d/yy","yyyy-mm-dd"];
        assert_eq!(format_records.len(),custom_formats.len());
        let custom_ids:HashMap<_,_>=custom_formats.iter().map(|&format| {
            let encoded=ustr16(format);
            let record=records.iter().find(|r|r.0==0x041E&&r.1.get(2..)==Some(encoded.as_slice())).unwrap();
            let id=u16::from_le_bytes(record.1[..2].try_into().unwrap());
            assert!(id>=164);
            (format,id)
        }).collect();
        let xf_formats:Vec<_>=records.iter().filter(|r|r.0==0x00E0).map(|r|u16::from_le_bytes(r.1[2..4].try_into().unwrap())).collect();
        for (row,_,_,_) in dates {
            for (i,format) in formats.iter().enumerate() {
                let col=i as i32+1;
                let cell=records.iter().find(|r|r.0==0x0006&&u16::from_le_bytes(r.1[0..2].try_into().unwrap())==row as u16-1&&u16::from_le_bytes(r.1[2..4].try_into().unwrap())==col as u16-1).unwrap();
                let xf=u16::from_le_bytes(cell.1[4..6].try_into().unwrap()) as usize;
                assert_eq!(xf_formats[xf],custom_ids[*format]);
            }
        }
        let back=Workbook::open(&bytes,FileKind::Xls,"XLS date formats").unwrap();
        assert_cells(&back);
        let xlsx=back.save(FileKind::Xlsx).unwrap();
        let saved=Workbook::open(&xlsx,FileKind::Xlsx,"XLSX date formats").unwrap();
        assert_cells(&saved);
    }

    #[test]
    fn weeknum_udf_tokens_records_and_formulas_survive_xls_edits_and_xlsx() {
        let mut w=Workbook::new("WEEKNUM");
        w.model.set_user_input(0,1,1,"60").unwrap();
        let formulas=[
            (1,2,"=WEEKNUM(1)","1"),
            (2,2,"=WEEKNUM(60)","9"),
            (3,2,"=WEEKNUM(A1)","9"),
            (4,2,"=WEEKNUM(A1,2)","10"),
            (5,2,"=WEEKNUM(60,14)","9"),
            (6,2,"=WEEKNUM(44561,14)","53"),
            (7,2,"=1+WEEKNUM(A1+1,14)","11"),
            (8,2,"=WEEKNUM(60,21)","#NUM!"),
        ];
        for (row,col,formula,_) in formulas {w.model.set_user_input(0,row,col,formula).unwrap();}
        w.model.evaluate();
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.formulas"));
        let bytes=export(&w).unwrap();
        let records=merged_records(&bytes);
        let addin=records.iter().find(|r|r.0==0x01AE&&r.1.len()>=4&&r.1[2..4]==0x3A01u16.to_le_bytes()).unwrap();
        assert_eq!(addin.1,&[1,0,1,0x3A]);
        let name=records.iter().find(|r|r.0==0x0023).unwrap();
        assert_eq!(&name.1[..8],&[0,0,0,0,0,0,7,1]);
        assert_eq!(String::from_utf16(&name.1[8..22].as_chunks::<2>().0.iter().map(|b|u16::from_le_bytes(*b)).collect::<Vec<_>>()).unwrap(),"WEEKNUM");
        assert_eq!(&name.1[22..24],&[0,0]);
        let extern_sheet=records.iter().find(|r|r.0==0x0017).unwrap();
        assert_eq!(u16::from_le_bytes(extern_sheet.1[..2].try_into().unwrap()),2);
        assert_eq!(&extern_sheet.1[8..14],&[1,0,0xFE,0xFF,0xFE,0xFF]);
        let raw=records.iter().find(|r|r.0==0x0006&&r.1[2..4]==[1,0]).unwrap();
        let cce=u16::from_le_bytes(raw.1[20..22].try_into().unwrap()) as usize;
        assert_eq!(&raw.1[22..22+cce],&[0x39,1,0,1,0,0,0,0x1E,1,0,0x42,2,0xFF,0]);
        let two=records.iter().find(|r|r.0==0x0006&&r.1[0..2]==[3,0]&&r.1[2..4]==[1,0]).unwrap();
        let cce=u16::from_le_bytes(two.1[20..22].try_into().unwrap()) as usize;
        assert_eq!(&two.1[22..22+cce],&[0x39,1,0,1,0,0,0,0x44,0,0,0,0xC0,0x1E,2,0,0x42,3,0xFF,0]);

        let mut back=Workbook::open(&bytes,FileKind::Xls,"weeknum").unwrap();
        for (row,col,formula,result) in formulas {
            assert_eq!(back.model.get_cell_content(0,row,col).unwrap(),formula);
            assert_eq!(back.model.get_formatted_cell_value(0,row,col).unwrap(),result, "{formula}");
        }
        back.model.set_user_input(0,1,1,"67").unwrap();
        back.model.evaluate();
        assert_eq!(back.model.get_cell_content(0,3,2).unwrap(),"=WEEKNUM(A1)");
        assert_eq!(back.model.get_formatted_cell_value(0,3,2).unwrap(),"10");
        assert_eq!(back.model.get_formatted_cell_value(0,7,2).unwrap(),"12");
        let xlsx=back.save(FileKind::Xlsx).unwrap();
        let saved=Workbook::open(&xlsx,FileKind::Xlsx,"weeknum xlsx").unwrap();
        assert_eq!(saved.model.get_cell_content(0,3,2).unwrap(),"=WEEKNUM(A1)");
        assert_eq!(saved.model.get_formatted_cell_value(0,3,2).unwrap(),"10");
        assert_eq!(saved.model.get_cell_content(0,8,2).unwrap(),"=WEEKNUM(60,21)");
        assert_eq!(saved.model.get_formatted_cell_value(0,8,2).unwrap(),"#NUM!");
    }

    #[test]
    fn weeknum_addin_xti_follows_all_sheet_xtis() {
        let mut w=Workbook::new("WEEKNUM XTI");w.model.rename_sheet(0,"Data").unwrap();w.model.new_sheet().unwrap();w.model.rename_sheet(1,"Result").unwrap();
        w.model.set_user_input(0,1,1,"60").unwrap();w.model.set_user_input(1,1,2,"=WEEKNUM(Data!A1,2)").unwrap();w.model.evaluate();
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.formulas"));
        let bytes=export(&w).unwrap();let records=merged_records(&bytes);
        let extern_sheet=records.iter().find(|r|r.0==0x0017).unwrap();
        assert_eq!(u16::from_le_bytes([extern_sheet.1[0],extern_sheet.1[1]]),3);
        assert_eq!(&extern_sheet.1[2..14],&[0,0,0,0,0,0,0,0,1,0,1,0]);
        assert_eq!(&extern_sheet.1[14..20],&[1,0,0xFE,0xFF,0xFE,0xFF]);
        let back=Workbook::open(&bytes,FileKind::Xls,"WEEKNUM XTI").unwrap();
        assert_eq!(back.model.get_cell_content(1,1,2).unwrap(),"=WEEKNUM(Data!A1,2)");
        assert_eq!(back.model.get_formatted_cell_value(1,1,2).unwrap(),"10");
    }

    #[test]
    fn whole_axis_and_mixed_references_survive_xls() {
        let mut w=Workbook::new("axes");w.model.rename_sheet(0,"数据 O'Brien>").unwrap();w.model.new_sheet().unwrap();
        for (row,col,value) in [(1,1,"1"),(2,1,"2"),(3,1,"3"),(65536,1,"9"),(1,2,"10"),(2,2,"20")] {w.model.set_user_input(0,row,col,value).unwrap();}
        w.model.set_user_input(1,1,1,"5").unwrap();w.model.set_user_input(1,2,2,"11").unwrap();
        let cases=[
            ("=SUM('数据 O''Brien>'!A:A)","15","18"),
            ("=SUM('数据 O''Brien>'!$A:$B)","45","48"),
            ("=SUM('数据 O''Brien>'!1:2)","33","36"),
            ("=SUM('数据 O''Brien>'!$2:$3)","25","28"),
            ("='数据 O''Brien>'!$A2+'数据 O''Brien>'!B$1","12","15"),
            ("=SUM('数据 O''Brien>'!A$3:$B1)","36","39"),
            ("='数据 O''Brien>'!A65536","9","9"),
            ("=SUM($A1:B$2)","16","16"),
        ];
        for (i,(f,_,_)) in cases.iter().enumerate() {w.model.set_user_input(1,i as i32+1,3,f).unwrap();}
        w.model.evaluate();assert!(!w.compatibility_report(FileKind::Xls).has("sheet.formulas"));
        let mut back=Workbook::open(&export(&w).unwrap(),FileKind::Xls,"back").unwrap();
        for (i,(f,before,_)) in cases.iter().enumerate() {
            assert_eq!(w.model.get_formatted_cell_value(1,i as i32+1,3).unwrap(),*before,"{f}");
            assert_eq!(back.model.get_formatted_cell_value(1,i as i32+1,3).unwrap(),*before,"{f}");
            assert!(back.model.get_cell_content(1,i as i32+1,3).unwrap().starts_with('='),"{f}");
        }
        assert_eq!(back.model.get_cell_content(1,5,3).unwrap(),cases[4].0);
        assert_eq!(back.model.get_cell_content(1,8,3).unwrap(),cases[7].0);
        back.model.set_user_input(0,2,1,"5").unwrap();back.model.evaluate();
        let twice=Workbook::open(&export(&back).unwrap(),FileKind::Xls,"twice").unwrap();
        for (i,(f,_,after)) in cases.iter().enumerate() {assert_eq!(twice.model.get_formatted_cell_value(1,i as i32+1,3).unwrap(),*after,"{f}");}
    }

    #[test]
    fn sparse_xls_does_not_materialize_default_blank_cells() {
        let mut w=Workbook::new("sparse");w.model.set_user_input(0,1,1,"1").unwrap();w.model.set_user_input(0,65536,1,"9").unwrap();
        let mut style=crate::calc::types::Style::default();style.font.b=true;
        w.model.set_selected_cell(3,2).unwrap();w.model.on_paste_styles(&[vec![style]]).unwrap();
        for _ in 0..3 {
            let bytes=export(&w).unwrap();assert!(bytes.len()<16_384,"sparse export grew to {} bytes",bytes.len());
            let c=pureoffice_opc::cfb_read::Cfb::open(&bytes).unwrap();let stream=c.stream("Workbook").unwrap();
            let mut at=0;let mut blanks=0;
            while at+4<=stream.len() {
                let tag=u16::from_le_bytes(stream[at..at+2].try_into().unwrap());let len=u16::from_le_bytes(stream[at+2..at+4].try_into().unwrap()) as usize;
                if tag==0x0201 {blanks+=1;}at+=4+len;
            }
            assert_eq!(blanks,1,"only the explicitly formatted blank should be emitted");
            w=Workbook::open(&bytes,FileKind::Xls,"back").unwrap();
            assert_eq!(w.model.get_formatted_cell_value(0,65536,1).unwrap(),"9");
            assert!(w.model.get_cell_style(0,3,2).unwrap().font.b);
            assert_eq!(w.model.get_cell_content(0,3,2).unwrap(),"");
        }
    }

    #[test]
    fn area_3d_uses_externsheet_mapping_not_sheet_index() {
        use std::io::{Read,Write};
        let mut w=Workbook::new("xti");w.model.rename_sheet(0,"Data").unwrap();w.model.new_sheet().unwrap();w.model.rename_sheet(1,"Result").unwrap();
        for (s,r,v) in [(0,1,"3"),(0,2,"4"),(1,1,"20"),(1,2,"30")] {w.model.set_user_input(s,r,2,v).unwrap();}
        w.model.set_user_input(1,1,4,"=SUM(Data!B1:B2)").unwrap();w.model.evaluate();
        let mut cfb=cfb::CompoundFile::open(std::io::Cursor::new(export(&w).unwrap())).unwrap();let mut stream=vec![];cfb.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();
        let mut at=0;let mut found=false;
        while at+4<=stream.len() {
            let kind=u16::from_le_bytes(stream[at..at+2].try_into().unwrap());let len=u16::from_le_bytes(stream[at+2..at+4].try_into().unwrap()) as usize;
            if kind==0x0017 {assert!(len>=8);stream[at+8..at+10].copy_from_slice(&1u16.to_le_bytes());stream[at+10..at+12].copy_from_slice(&1u16.to_le_bytes());found=true;break;}
            at+=4+len;
        }
        assert!(found);cfb.open_stream("/Workbook").unwrap().write_all(&stream).unwrap();cfb.flush().unwrap();
        let back=Workbook::open(&cfb.into_inner().into_inner(),FileKind::Xls,"xti").unwrap();
        assert_eq!(back.model.get_formatted_cell_value(1,1,4).unwrap(),"50");
        assert!(back.model.get_cell_content(1,1,4).unwrap().contains("Result!"));
    }
}
