//! Cell styles for .xls / .et (BIFF8) input: calamine keeps only each
//! XF's number-format id, so we re-read the `Workbook` stream ourselves —
//! globals FONT / FORMAT / XF / PALETTE, then every sheet's ROW / COLINFO
//! and per-cell ixfe — and stamp matching IronCalc [`Style`]s. Priority is
//! cell xf > row xf (ghost) > column xf; number formats inherit only when
//! the cell fAtrNum bit requests it and the parent style marks the field valid.

use crate::calc::types::{
    Alignment, Border, BorderItem, BorderStyle, Color, Fill, Font, FontScheme, HorizontalAlignment as Ha, Style,
    VerticalAlignment as Va,
};
use crate::{Error, Workbook};
use pureoffice_opc::cfb_read::Cfb;
use std::collections::{BTreeMap, HashMap};

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}

/// `(id, data)` records of one BIFF substream slice.
fn records(mut b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = vec![];
    while b.len() >= 4 {
        let (id, len) = (u16_at(b, 0), u16_at(b, 2) as usize);
        b = &b[4..];
        if b.len() < len {
            break;
        }
        out.push((id, &b[..len]));
        b = &b[len..];
    }
    out
}

/// XLUnicodeString: `cch` (1 or 2 bytes), option flags, then characters —
/// 1 byte each when bit0 of flags is clear, UTF-16LE when set. Rich/ext
/// tails (bits 3/2) sit after the characters and are ignored.
fn unicode_string(d: &[u8], cch_bytes: usize) -> String {
    if d.len() <= cch_bytes {
        return String::new();
    }
    let cch = match cch_bytes {
        1 => d[0] as usize,
        _ => u16_at(d, 0) as usize,
    };
    let f = d[cch_bytes];
    let mut o = cch_bytes + 1;
    if f & 0x08 != 0 {
        o += 2;
    }
    if f & 0x04 != 0 {
        o += 4;
    }
    if f & 0x01 != 0 {
        let n = (d.len().saturating_sub(o) / 2).min(cch);
        let chars = d[o..o + n * 2].as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p)).collect::<Vec<_>>();
        String::from_utf16_lossy(&chars)
    } else {
        d[o..(o + cch).min(d.len())].iter().map(|&c| char::from(c)).collect()
    }
}

/// The BIFF8 default palette (ICV 8–63).
pub(super) const PALETTE: [u32; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080,
    0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF,
    0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF,
    0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300,
    0x993300, 0x993366, 0x333399, 0x333333,
];

/// ICV 0–7 are fixed colors, independent of the mutable palette at 8–63.
fn color(pal: &[u32; 56], icv: u16) -> Color {
    match icv {
        0..=7 => Color::Rgb(format!("#{:06X}", [0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF][icv as usize])),
        8..=63 => Color::Rgb(format!("#{:06X}", pal[icv as usize - 8])),
        _ => Color::None,
    }
}

fn border_color(pal: &[u32; 56], icv: u16) -> Color {
    if icv == 0 { Color::None } else { color(pal, icv) }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct RawFont {
    record_id: u16,
    sz: i32,
    b: bool,
    i: bool,
    u: bool,
    strike: bool,
    icv: u16,
    family: i32,
    name: String,
    raw: Vec<u8>,
}

#[derive(Clone, Default)]
struct RawXf {
    style: bool,
    ifnt: u16,
    ifmt: u16,
    parent: u16,
    atr: u8,
    alc: u8,
    alc_v: u8,
    wrap: bool,
    dg: [u8; 4],
    icv_b: [u16; 4],
    dg_diag: u8,
    icv_diag: u16,
    diagonal_up: bool,
    diagonal_down: bool,
    locked: bool,
    hidden: bool,
    fls: u8,
    icv_fore: u16,
    icv_back: u16,
}

/// XF/CellXF/StyleXF share the same 20-byte layout (BIFF8). Byte 9 carries
/// CellXF's fAtr* flags; the border and fill blocks are packed u32s at 10 and
/// 14, colors a u16 at 18.
fn parse_xf(d: &[u8]) -> RawXf {
    let flags = u16_at(d, 4);
    let atr = d.get(9).copied().unwrap_or(0);
    let (bd, fl) = (u32_at(d, 10), u32_at(d, 14));
    let alc = d.get(6).copied().unwrap_or(0);
    RawXf {
        ifnt: u16_at(d, 0),
        ifmt: u16_at(d, 2),
        style: flags & 0x04 != 0,
        parent: flags >> 4,
        locked: flags & 0x01 != 0,
        hidden: flags & 0x02 != 0,
        atr,
        alc: alc & 0x07,
        wrap: alc & 0x08 != 0,
        alc_v: (alc >> 4) & 0x07,
        dg: [(bd & 0x0F) as u8, ((bd >> 4) & 0x0F) as u8, ((bd >> 8) & 0x0F) as u8, ((bd >> 12) & 0x0F) as u8],
        icv_b: [((bd >> 16) & 0x7F) as u16, ((bd >> 23) & 0x7F) as u16, (fl & 0x7F) as u16, ((fl >> 7) & 0x7F) as u16],
        dg_diag: ((fl >> 21) & 0x0F) as u8,
        icv_diag: ((fl >> 14) & 0x7F) as u16,
        diagonal_down: bd & (1 << 30) != 0,
        diagonal_up: bd & (1 << 31) != 0,
        fls: ((fl >> 26) & 0x3F) as u8,
        icv_fore: u16_at(d, 18) & 0x7F,
        icv_back: (u16_at(d, 18) >> 7) & 0x7F,
    }
}

fn border_item(dg: u8, c: Color) -> Option<BorderItem> {
    use BorderStyle as B;
    // IronCalc has no Hair/DashDot/DashDotDot; nearest weight wins.
    let style = match dg {
        0 => return None,
        1 | 7 => B::Thin,
        2 => B::Medium,
        3 | 4 => B::Dotted,
        5 => B::Thick,
        6 => B::Double,
        8 => B::MediumDashed,
        9 | 10 => B::MediumDashDot,
        11 | 12 => B::MediumDashDotDot,
        13 => B::SlantDashDot,
        _ => B::Thin,
    };
    Some(BorderItem { style, color: c })
}

struct Globals {
    fonts: Vec<RawFont>,
    fmt: HashMap<u16, String>,
    xfs: Vec<RawXf>,
    pal: [u32; 56],
    sheet_offsets: Vec<u32>,
    legacy_pureoffice: bool,
}

fn parse_globals(b: &[u8]) -> Globals {
    let mut g = Globals { fonts: vec![], fmt: HashMap::new(), xfs: vec![], pal: PALETTE, sheet_offsets: vec![], legacy_pureoffice: false };
    let mut write_access_pureoffice = false;
    for (id, d) in records(b) {
        match id {
            0x0031 | 0x0231 => {
                // FONT (BIFF8) / FONT2 also stores cch + grbit name.
                // FONT: dyHeight grbit icv bls sss | uls family charset _ | name
                let flags = u16_at(d, 2);
                g.fonts.push(RawFont {
                    record_id: id,
                    sz: (u16_at(d, 0) / 20).max(1) as i32,
                    i: flags & 0x02 != 0,
                    strike: flags & 0x08 != 0,
                    b: u16_at(d, 6) >= 700,
                    icv: u16_at(d, 4),
                    u: d.get(10).is_some_and(|&u| u != 0),
                    family: d.get(11).copied().unwrap_or(0) as i32,
                    name: unicode_string(d.get(14..).unwrap_or_default(), 1),
                    raw: d.to_vec(),
                });
            }
            0x041E => {
                g.fmt.insert(u16_at(d, 0), unicode_string(&d[2..], 2));
            }
            0x00E0 => g.xfs.push(parse_xf(d)),
            0x0092 => {
                let n = u16_at(d, 0) as usize;
                if let Some(entries) = d.get(2..) {
                    for (i, c) in entries.as_chunks::<4>().0.iter().take(n.min(56)).enumerate() {
                        g.pal[i] = u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2]);
                    }
                }
            }
            0x0085 => g.sheet_offsets.push(u32_at(d, 0)),
            0x005C => write_access_pureoffice = unicode_string(d, 2) == "PureOffice",
            0x000A => break,
            _ => {}
        }
    }
    let cell_xfs: Vec<_> = g.xfs.iter().filter(|xf| !xf.style).collect();
    g.legacy_pureoffice = write_access_pureoffice
        && g.fonts.len() >= 5
        && g.fonts[..5].iter().all(|font| font == &g.fonts[0])
        && !cell_xfs.is_empty()
        && cell_xfs.iter().all(|xf| xf.atr == 0x3F);
    g
}

/// One sheet substream: explicit (cell → ixfe), ghost row xfs, column
/// defaults and column widths.
#[derive(Default)]
struct SheetStyles {
    cells: HashMap<(i32, i32), u16>,
    rows: HashMap<i32, u16>,
    cols: Vec<(i32, i32, u16, u16)>,
    heights: Vec<(i32, u16, bool, bool)>,
}

fn parse_sheet(b: &[u8]) -> SheetStyles {
    let mut cells = HashMap::new();
    let mut rows = HashMap::new();
    let mut cols = vec![]; // (first, last, ixfe, width in 1/256 char)
    let mut heights = vec![];
    for (id, d) in records(b) {
        match id {
            0x000A => break,
            // NUMBER/LABELSST/RK/FORMULA/BOOLERR/LABEL/RSTRING/BLANK all
            // start rw(2) col(2) ixfe(2).
            _ if matches!(id, 0x0201 | 0x0203 | 0x00FD | 0x027E | 0x0006 | 0x0205 | 0x0204 | 0x00D6) => {
                if d.len() >= 6 {
                    cells.insert((i32::from(u16_at(d, 0)) + 1, i32::from(u16_at(d, 2)) + 1), u16_at(d, 4));
                }
            }
            0x00BD => {
                // MULRK: rw colFirst (ixfe rk)* colLast
                let n = d.len().saturating_sub(4) / 6;
                let (r, c0) = (i32::from(u16_at(d, 0)) + 1, i32::from(u16_at(d, 2)) + 1);
                for k in 0..n {
                    cells.insert((r, c0 + k as i32), u16_at(d, 4 + k * 6));
                }
            }
            0x00BE => {
                // MULBLANK: rw colFirst ixfe* colLast
                let n = d.len().saturating_sub(4) / 2;
                let (r, c0) = (i32::from(u16_at(d, 0)) + 1, i32::from(u16_at(d, 2)) + 1);
                for k in 0..n {
                    cells.insert((r, c0 + k as i32), u16_at(d, 4 + k * 2));
                }
            }
            0x0208 => {
                if d.len() < 16 { continue; }
                // ROW: fGhostDirty (grbit bit 7) + row default ixfe (bits
                // 28..40 of the u32 at 12) style cells with no record.
                let g2 = u32_at(d, 12);
                heights.push((i32::from(u16_at(d, 0)) + 1, u16_at(d, 6), g2 & 0x20 != 0, g2 & 0x40 != 0));
                let ix = ((g2 >> 16) & 0xFFF) as u16;
                if g2 & 0x80 != 0 && ix != 0xFFF {
                    rows.insert(i32::from(u16_at(d, 0)) + 1, ix);
                }
            }
            0x007D => {
                // COLINFO: colFirst colLast width ixfe options
                let (c1, c2) = (i32::from(u16_at(d, 0)) + 1, i32::from(u16_at(d, 2)) + 1);
                cols.push((c1, c2.min(c1 + 255), u16_at(d, 6) & 0x3FFF, u16_at(d, 4)));
            }
            _ => {}
        }
    }
    SheetStyles { cells, rows, cols, heights }
}

/// Resolve the number format: a clear fAtrNum bit requests inheritance from
/// a valid parent StyleXF (ixfParent).
fn inherited_ifmt(x:&RawXf,parent:Option<&RawXf>,mask:u8)->u16 {
    if x.atr&mask==0 && let Some(parent)=parent.filter(|parent|parent.style&&parent.atr&mask==0) {
        return parent.ifmt;
    }
    x.ifmt
}

fn to_style(g: &Globals, ix: u16) -> Option<Style> {
    let x = g.xfs.get(ix as usize)?;
    if x.style {
        return None;
    }
    let p = (x.parent != 0xFFF).then(|| g.xfs.get(x.parent as usize)).flatten();
    let attr_set = |legacy, standard| x.atr & if g.legacy_pureoffice { legacy } else { standard } != 0;
    let pick = |atr: bool| !atr && p.is_some();
    let ifnt = if pick(attr_set(0x02, 0x08)) { p.map_or(x.ifnt, |p| p.ifnt) } else { x.ifnt };
    let ifmt=inherited_ifmt(x,p,if g.legacy_pureoffice {0x01} else {0x04});
    let font_ix = match (g.legacy_pureoffice, ifnt) {
        (false, 4) => 0,
        (false, n) if n > 4 => (n - 1) as usize,
        (_, n) => n as usize,
    };
    let f = g.fonts.get(font_ix).or_else(|| g.fonts.first()).cloned().unwrap_or_default();
    let num_fmt = g.fmt.get(&ifmt).cloned().unwrap_or_else(|| crate::calc::number_format::get_num_fmt(ifmt as i32, &[]));
    let num_fmt = if num_fmt.eq_ignore_ascii_case("general") { "general".into() } else { num_fmt };
    let (alc, alc_v, wrap) = if pick(attr_set(0x04, 0x10)) { p.map_or((x.alc, x.alc_v, x.wrap), |p| (p.alc, p.alc_v, p.wrap)) } else { (x.alc, x.alc_v, x.wrap) };
    let border_fields = |xf: &RawXf| (xf.dg, xf.icv_b, xf.dg_diag, xf.icv_diag, xf.diagonal_up, xf.diagonal_down);
    let (dg, icv_b, dg_diag, icv_diag, diagonal_up, diagonal_down) = if pick(attr_set(0x08, 0x20)) { p.map_or(border_fields(x), border_fields) } else { border_fields(x) };
    let (fls, fore, back) = if pick(attr_set(0x10, 0x40)) { p.map_or((x.fls, x.icv_fore, x.icv_back), |p| (p.fls, p.icv_fore, p.icv_back)) } else { (x.fls, x.icv_fore, x.icv_back) };
    let (locked, hidden) = if pick(attr_set(0x20, 0x80)) { p.map_or((x.locked, x.hidden), |p| (p.locked, p.hidden)) } else { (x.locked, x.hidden) };
    let alignment = if alc != 0 || alc_v != 2 || wrap {
        Some(Alignment {
            horizontal: match alc {
                1 => Ha::Left,
                2 => Ha::Center,
                3 => Ha::Right,
                4 => Ha::Fill,
                5 => Ha::Justify,
                6 => Ha::CenterContinuous,
                7 => Ha::Distributed,
                _ => Ha::General,
            },
            vertical: match alc_v {
                0 => Va::Top,
                1 => Va::Center,
                3 => Va::Justify,
                4 => Va::Distributed,
                _ => Va::Bottom,
            },
            wrap_text: wrap,
        })
    } else {
        None
    };
    let fill_color = if fls == 0 {
        Color::None
    } else {
        let c = color(&g.pal, fore);
        if c.is_none() { color(&g.pal, back) } else { c }
    };
    Some(Style {
        num_fmt,
        alignment,
        font: Font {
            strike: f.strike,
            u: f.u,
            b: f.b,
            i: f.i,
            sz: f.sz.max(1),
            color: color(&g.pal, f.icv),
            name: if f.name.is_empty() { "Calibri".into() } else { f.name },
            family: f.family,
            scheme: FontScheme::Minor,
        },
        fill: Fill { color: fill_color },
        border: Border {
            left: border_item(dg[0], border_color(&g.pal, icv_b[0])),
            right: border_item(dg[1], border_color(&g.pal, icv_b[1])),
            top: border_item(dg[2], border_color(&g.pal, icv_b[2])),
            bottom: border_item(dg[3], border_color(&g.pal, icv_b[3])),
            diagonal: border_item(dg_diag, border_color(&g.pal, icv_diag)),
            diagonal_up,
            diagonal_down,
        },
        quote_prefix: false,
        locked,
        hidden,
    })
}

/// Paint `st` on `(r, c1..=c2)` of the selected sheet in one paste.
fn paint(w: &mut Workbook, r: i32, c1: i32, c2: i32, st: &Style) {
    if w.model.set_selected_cell(r, c1).is_err() {
        return;
    }
    let _ = w.model.set_selected_range(r, c1, r, c2);
    let _ = w.model.on_paste_styles(&[vec![st.clone()]]);
}

fn install_default_style(w: &mut Workbook, style: Option<&Style>, sheets: &[SheetStyles]) -> Result<(), Error> {
    let mut workbook = w.model.get_model().workbook.clone();
    if workbook.styles.cell_xfs.is_empty() || workbook.styles.cell_style_xfs.is_empty() {
        return Err(Error::Corrupt("missing default style records".into()));
    }
    if let Some(style) = style {
        let old = workbook.styles.cell_xfs[0].clone();
        workbook.styles.create_new_style(style);
        let xf = workbook.styles.cell_xfs.pop().ok_or_else(|| Error::Corrupt("missing default cell xf".into()))?;
        // Quoted text can create an XF while raw values are being imported.
        for cell in &mut workbook.styles.cell_xfs {
            if !cell.apply_font && cell.font_id == old.font_id { cell.font_id = xf.font_id; }
            if !cell.apply_fill && cell.fill_id == old.fill_id { cell.fill_id = xf.fill_id; }
            if !cell.apply_border && cell.border_id == old.border_id { cell.border_id = xf.border_id; }
            if !cell.apply_number_format && cell.num_fmt_id == old.num_fmt_id { cell.num_fmt_id = xf.num_fmt_id; }
            if !cell.apply_alignment && cell.alignment == old.alignment { cell.alignment = xf.alignment.clone(); }
        }
        let style_xf = &mut workbook.styles.cell_style_xfs[0];
        style_xf.num_fmt_id = xf.num_fmt_id;
        style_xf.font_id = xf.font_id;
        style_xf.fill_id = xf.fill_id;
        style_xf.border_id = xf.border_id;
        workbook.styles.cell_xfs[0] = xf;
    }
    for (worksheet, parsed) in workbook.worksheets.iter_mut().zip(sheets) {
        for &(r, twips, hidden, custom_height) in &parsed.heights {
            let index = worksheet.rows.iter().position(|row| row.r == r).unwrap_or_else(|| {
                worksheet.rows.push(crate::calc::types::Row { r, height: 16., custom_format: false, custom_height, s: 0, hidden });
                worksheet.rows.len() - 1
            });
            let row = &mut worksheet.rows[index];
            if (2..=8192).contains(&twips) { row.height = f64::from(twips) / 20.; }
            row.hidden = hidden;
            row.custom_height = custom_height;
        }
    }
    let model = crate::calc::Model::from_workbook(workbook, crate::LANG).map_err(Error::Corrupt)?;
    w.model = crate::UserModel::from_model(model);
    Ok(())
}

/// Stamp BIFF8 styles + column widths from `bytes` into the loaded model.
pub fn apply(w: &mut Workbook, bytes: &[u8]) -> Result<(), Error> {
    let Some(c) = Cfb::open(bytes) else { return Ok(()) };
    let Some(stream) = c.stream("Workbook").or_else(|| c.stream("Book")) else { return Ok(()) };
    let g = parse_globals(&stream);
    if g.xfs.is_empty() {
        return Ok(());
    }
    let sheets = w.model.get_worksheets_properties().len();
    let sheet_styles: Vec<_> = g.sheet_offsets.iter().take(sheets).map(|&off| stream.get(off as usize..).map(parse_sheet).unwrap_or_default()).collect();
    let default_style = to_style(&g, 15);
    install_default_style(w, default_style.as_ref(), &sheet_styles)?;
    let default_style = default_style.unwrap_or_else(|| w.model.get_cell_style(0, 1, 1).unwrap_or_default());
    let mut styles: HashMap<u16, Style> = HashMap::new();
    // ixfe 15 is the "Normal" cell xf real files stamp everywhere;
    // painting default styles cell by cell is pure noise.
    let mut style_of = |g: &Globals, ix: u16| {
        if ix == 15 || ix == 0xFFF || g.xfs.get(ix as usize).is_none_or(|x| x.style) {
            return None;
        }
        let st = styles.entry(ix).or_insert_with(|| to_style(g, ix).unwrap_or_default());
        if st == &default_style { None } else { Some(st.clone()) }
    };
    for (si, parsed) in sheet_styles.into_iter().enumerate() {
        let sheet = si as u32;
        if w.model.set_selected_sheet(sheet).is_err() {
            continue;
        }
        let SheetStyles { cells, rows, cols, .. } = parsed;
        for &(c1, c2, _, width) in &cols {
            if width > 0 && width < 0xFFFF {
                let _ = w.model.set_columns_width(sheet, c1, c2, f64::from(width) / 256. * 9.);
            }
        }
        let (ur, uc) = w.used(sheet);
        // Explicit cell xfs first, batched per xf into row runs.
        let mut by_xf: BTreeMap<u16, Vec<(i32, i32)>> = BTreeMap::new();
        for (&(r, c), &ix) in &cells {
            by_xf.entry(ix).or_default().push((r, c));
        }
        for (ix, mut list) in by_xf {
            let Some(st) = style_of(&g, ix) else { continue };
            list.sort_unstable();
            let mut i = 0;
            while i < list.len() {
                let (r, c1) = list[i];
                let mut c2 = c1;
                while list.get(i + 1) == Some(&(r, c2 + 1)) {
                    c2 += 1;
                    i += 1;
                }
                paint(w, r, c1, c2, &st);
                i += 1;
            }
        }
        // Row ghosts: the row default xf covers columns with no cell
        // record (Excel paints styled-but-empty cells).
        let explicit: HashMap<(i32, i32), u16> = cells;
        for (r, ix) in &rows {
            let Some(st) = style_of(&g, *ix) else { continue };
            let mut c = 1;
            while c <= uc {
                if explicit.contains_key(&(*r, c)) {
                    c += 1;
                    continue;
                }
                let c1 = c;
                while c <= uc && !explicit.contains_key(&(*r, c)) {
                    c += 1;
                }
                paint(w, *r, c1, c - 1, &st);
            }
        }
        // Column xfs cover whatever is still unstyled (bounded by ur).
        for &(c1, c2, ix, _) in &cols {
            let Some(st) = style_of(&g, ix) else { continue };
            let mut r = 1;
            while r <= ur {
                let mut missing = vec![];
                let mut c = c1;
                while c <= c2.min(uc) {
                    if explicit.contains_key(&(r, c)) || rows.contains_key(&r) {
                        break;
                    }
                    missing.push(c);
                    c += 1;
                }
                if !missing.is_empty() {
                    paint(w, r, missing[0], *missing.last().unwrap(), &st);
                }
                r += 1;
            }
        }
    }
    let _ = w.model.set_selected_sheet(0);
    let _ = w.model.set_selected_cell(1, 1);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Workbook;
    use pureoffice_opc::FileKind;

    fn rec(out: &mut Vec<u8>, ty: u16, data: &[u8]) {
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }

    fn xf(ifnt: u16, ifmt: u16, style: bool, align: u8, atr: u8, bd: u32, fl: u32, icv: u16) -> Vec<u8> {
        let mut v = vec![];
        v.extend_from_slice(&ifnt.to_le_bytes());
        v.extend_from_slice(&ifmt.to_le_bytes());
        v.extend_from_slice(&(if style { 0xFFF5u16 } else { 0x0000 }).to_le_bytes());
        v.extend_from_slice(&[align, 0, 0, atr]);
        v.extend_from_slice(&bd.to_le_bytes());
        v.extend_from_slice(&fl.to_le_bytes());
        v.extend_from_slice(&icv.to_le_bytes());
        v
    }

    fn cell_xf(ifmt:u16,parent:u16,atr:u8)->Vec<u8> {
        let mut v=xf(0,ifmt,false,0x20,atr,0,0,0);v[4..6].copy_from_slice(&(parent<<4).to_le_bytes());v
    }

    fn format_record(index:u16,format:&str)->Vec<u8> {
        let chars:Vec<_>=format.encode_utf16().collect();let mut v=index.to_le_bytes().to_vec();v.extend_from_slice(&(chars.len() as u16).to_le_bytes());v.push(1);for c in chars {v.extend_from_slice(&c.to_le_bytes());}v
    }

    fn font(h: u16, grbit: u16, bold: u16, icv: u16, name: &str) -> Vec<u8> {
        let mut v = vec![];
        v.extend_from_slice(&h.to_le_bytes());
        v.extend_from_slice(&grbit.to_le_bytes());
        v.extend_from_slice(&icv.to_le_bytes());
        v.extend_from_slice(&bold.to_le_bytes());
        v.extend_from_slice(&[0, 0, 0, 0, 1, 0]); // sss, uls, family, charset, reserved
        v.push(name.encode_utf16().count() as u8);
        v.push(1);
        v.extend_from_slice(name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>().as_slice());
        v
    }

    fn paste_style(w: &mut Workbook, row: i32, col: i32, style: Style) {
        w.model.set_selected_cell(row, col).unwrap();
        w.model.on_paste_styles(&[vec![style]]).unwrap();
    }

    fn set_default_style(w: &mut Workbook, style: &Style) {
        let mut workbook = w.model.get_model().workbook.clone();
        workbook.styles.create_new_style(style);
        let xf = workbook.styles.cell_xfs.pop().unwrap();
        let style_xf = &mut workbook.styles.cell_style_xfs[0];
        style_xf.num_fmt_id = xf.num_fmt_id;
        style_xf.font_id = xf.font_id;
        style_xf.fill_id = xf.fill_id;
        style_xf.border_id = xf.border_id;
        workbook.styles.cell_xfs[0] = xf;
        let model = crate::calc::Model::from_workbook(workbook, crate::LANG).unwrap();
        w.model = crate::UserModel::from_model(model);
    }

    #[test]
    fn parses_biff8_styles() {
        let mut g = vec![];
        rec(&mut g, 0x0031, &font(240, 0x02, 700, 9, "黑体")); // 12pt italic bold, red
        for _ in 0..15 {
            rec(&mut g, 0x00E0, &xf(0, 0, true, 0x20, 0, 0, 0, 0x20C0));
        }
        // cell xf: bold-red-italic 12pt 黑体, 0% format, center, thin box, solid yellow fill
        let bd = 0x0001_1111u32; // all four sides thin, color idx auto
        let fl = (9u32 << 7) | (13u32) | (1u32 << 26); // top/bot color 9; solid
        rec(&mut g, 0x00E0, &xf(0, 9, false, 0x32, 0x7C, bd, fl, (10u16) | (64 << 7)));
        let gl = parse_globals(&g);
        assert_eq!(gl.fonts.len(), 1);
        let st = to_style(&gl, 15).unwrap();
        assert!(st.font.b && st.font.i && st.font.name == "黑体" && st.font.sz == 12, "{st:?}");
        assert_eq!(st.font.family, 0);
        assert_eq!(st.num_fmt, "0%");
        assert!(st.alignment.as_ref().is_some_and(|a| a.horizontal == Ha::Center));
        assert!(matches!(st.fill.color, Color::Rgb(_)));
        assert!(st.border.left.is_some() && st.border.bottom.is_some());
    }

    #[test]
    fn xls_fixed_and_mutable_palette_indices_are_distinct_and_short_records_are_safe() {
        let mut raw = vec![];
        let mut palette = 56u16.to_le_bytes().to_vec();
        for i in 0..56u8 { palette.extend_from_slice(&[0x12, i, 0x34, 0]); }
        rec(&mut raw, 0x0092, &palette);
        rec(&mut raw, 0x0031, &font(240, 0, 400, 0, "Arial"));
        for _ in 0..15 { rec(&mut raw, 0x00E0, &xf(0, 0, true, 0x20, 0, 0, 0, 0x20C0)); }
        rec(&mut raw, 0x00E0, &xf(0, 0, false, 0x20, 0xFC, 1 | (8 << 16), 1 << 26, 1 | (65 << 7)));
        let g = parse_globals(&raw);
        assert_eq!(g.pal[0], 0x120034);
        assert_eq!(g.pal[55], 0x123734);
        for (index, rgb) in ["#000000", "#FFFFFF", "#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#FF00FF", "#00FFFF"].iter().enumerate() {
            assert_eq!(color(&g.pal, index as u16), Color::Rgb((*rgb).into()));
        }
        assert_eq!(color(&g.pal, 8), Color::Rgb("#120034".into()));
        assert_eq!(color(&g.pal, 63), Color::Rgb("#123734".into()));
        for index in [64, 65, 81, 32767] { assert_eq!(color(&g.pal, index), Color::None); }
        let st = to_style(&g, 15).unwrap();
        assert_eq!(st.font.color, Color::Rgb("#000000".into()));
        assert_eq!(st.fill.color, Color::Rgb("#FFFFFF".into()));
        assert_eq!(st.border.left.unwrap().color, Color::Rgb("#120034".into()));
        assert_eq!(border_color(&g.pal, 0), Color::None);

        for body in [&[][..], &[1][..], &[56, 0, 0xAA, 0xBB, 0xCC][..]] {
            let mut truncated = vec![];
            rec(&mut truncated, 0x0092, body);
            assert_eq!(parse_globals(&truncated).pal, PALETTE);
        }
        assert_eq!(parse_xf(&[0, 0]).dg_diag, 0);
    }

    #[test]
    fn xls_non_solid_pattern_keeps_foreground_color_as_approximation() {
        let mut raw = vec![];
        rec(&mut raw, 0x0092, &[1, 0, 0x23, 0x45, 0x67, 0]);
        rec(&mut raw, 0x0031, &font(240, 0, 400, 0x7FFF, "Arial"));
        for _ in 0..15 { rec(&mut raw, 0x00E0, &xf(0, 0, true, 0x20, 0, 0, 0, 0x20C0)); }
        rec(&mut raw, 0x00E0, &xf(0, 0, false, 0, 0xFC, 0, 2 << 26, 8 | (65 << 7)));
        assert_eq!(to_style(&parse_globals(&raw), 15).unwrap().fill.color, Color::Rgb("#234567".into()));
    }

    #[test]
    fn xls_palette_fill_borders_diagonals_and_formula_survive_two_passes_and_xlsx() {
        use BorderStyle as Bs;
        let parse_rgb = |s: &str| u32::from_str_radix(s.strip_prefix('#').unwrap(), 16).ok();
        let mut w = Workbook::new("colors");
        let theme = w.model.get_model().workbook.theme.clone();
        let mut default = Style::default();
        default.font.color = Color::Theme(4, 0.25);
        default.fill.color = Color::Rgb("#ABCDEF".into());
        let edge = |style, color| Some(BorderItem { style, color });
        default.border.left = edge(Bs::Thin, Color::None);
        default.border.right = edge(Bs::Medium, Color::Rgb("#000000".into()));
        default.border.top = edge(Bs::Dotted, Color::Rgb("#001122".into()));
        default.border.bottom = edge(Bs::Thick, Color::Rgb("#334455".into()));
        default.border.diagonal = edge(Bs::Double, Color::Rgb("#556677".into()));
        default.border.diagonal_up = true;
        default.border.diagonal_down = true;
        set_default_style(&mut w, &default);
        w.model.set_user_input(0, 1, 1, "4").unwrap();
        w.model.set_user_input(0, 1, 2, "=A1+3").unwrap();

        let mut black = Style::default();
        black.font.color = Color::Rgb("#000000".into());
        black.fill.color = Color::Theme(5, -0.25);
        black.border.diagonal = edge(Bs::Thin, Color::None);
        black.border.diagonal_down = true;
        paste_style(&mut w, 3, 1, black);
        paste_style(&mut w, 3, 3, Style::default());
        let variants = [Bs::Thin, Bs::Medium, Bs::Dotted, Bs::Thick, Bs::Double, Bs::MediumDashed, Bs::MediumDashDot, Bs::MediumDashDotDot, Bs::SlantDashDot];
        for (i, style) in variants.iter().enumerate() {
            let row = 6 + (i as i32 * 2);
            w.model.set_user_input(0, row, 1, "x").unwrap();
            let mut st = Style::default();
            st.border.left = edge(style.clone(), Color::Rgb("#aBcDeF".into()));
            paste_style(&mut w, row, 1, st);
        }

        let first = w.save(FileKind::Xls).unwrap();
        let cfb = Cfb::open(&first).unwrap();
        let stream = cfb.stream("Workbook").unwrap();
        let records = records(&stream).into_iter().collect::<Vec<_>>();
        let ids = records.iter().map(|(ty, _)| *ty).collect::<Vec<_>>();
        assert!(ids.iter().position(|id| *id == 0x0293).unwrap() < ids.iter().position(|id| *id == 0x0092).unwrap());
        assert!(ids.iter().position(|id| *id == 0x0092).unwrap() < ids.iter().position(|id| *id == 0x0160).unwrap());
        let palette = records.iter().find(|(ty, _)| *ty == 0x0092).unwrap().1;
        assert_eq!(palette.len(), 226);
        assert_eq!(u16_at(palette, 0), 56);
        let expected = [0x000000, 0x001122, 0x334455, 0x556677, 0xABCDEF, parse_rgb(&theme.resolve(4, 0.25)).unwrap(), parse_rgb(&theme.resolve(5, -0.25)).unwrap()]
            .into_iter().collect::<std::collections::BTreeSet<_>>();
        let used = expected.len();
        for (offset, rgb) in expected.iter().enumerate() {
            assert_eq!(&palette[2 + offset * 4..6 + offset * 4], &[(*rgb >> 16) as u8, (*rgb >> 8) as u8, *rgb as u8, 0]);
        }
        assert!(palette[2 + used * 4..].iter().all(|byte| *byte == 0));
        let xfs = records.iter().filter(|(ty, _)| *ty == 0x00E0).map(|(_, bytes)| *bytes).collect::<Vec<_>>();
        let font_icv = 8 + expected.iter().position(|rgb| *rgb == parse_rgb(&theme.resolve(4, 0.25)).unwrap()).unwrap() as u16;
        let black_icv = 8u16;
        let raw = parse_globals(&stream);
        assert!(to_style(&raw, 15).is_some_and(|style| style.border.diagonal_up && style.border.diagonal_down));
        assert_eq!(raw.fonts[0].icv, font_icv);
        assert!(raw.fonts.iter().any(|font| font.icv == black_icv));
        for ix in [0, 15] {
            let xf = xfs[ix];
            let bd = u32_at(xf, 10);
            let fl = u32_at(xf, 14);
            assert_eq!(bd & 0xFFFF, 0x5421);
            assert_eq!((bd >> 16) & 0x7F, 64);
            assert_eq!((bd >> 23) & 0x7F, u32::from(black_icv));
            assert_eq!(bd >> 30, 3);
            assert_eq!((fl >> 21) & 0x0F, 6);
            assert_eq!((fl >> 25) & 1, 0);
            assert_eq!((fl >> 26) & 0x3F, 1);
            assert_eq!(fl & 0x7F, 8 + expected.iter().position(|rgb| *rgb == 0x001122).unwrap() as u32);
            assert_eq!((fl >> 7) & 0x7F, 8 + expected.iter().position(|rgb| *rgb == 0x334455).unwrap() as u32);
            assert_eq!((fl >> 14) & 0x7F, 8 + expected.iter().position(|rgb| *rgb == 0x556677).unwrap() as u32);
            assert_eq!(u16_at(xf, 18) & 0x7F, 8 + expected.iter().position(|rgb| *rgb == 0xABCDEF).unwrap() as u16);
            assert_eq!((u16_at(xf, 18) >> 7) & 0x7F, 65);
        }
        assert_eq!(xfs[15][9], 0xFC);
        let mut current = Workbook::open(&first, FileKind::Xls, "pass1").unwrap();
        for pass in 0..3 {
            let base = current.model.get_cell_style(0, 20, 20).unwrap();
            assert_eq!(base.font.color, Color::Rgb(format!("#{:06X}", parse_rgb(&theme.resolve(4, 0.25)).unwrap())));
            assert_eq!(base.fill.color, Color::Rgb("#ABCDEF".into()));
            assert_eq!(base.border.diagonal.as_ref().unwrap().style, Bs::Double);
            assert!(base.border.diagonal_up && base.border.diagonal_down, "pass {pass}: {:?}", base.border);
            let styled_blank = current.model.get_cell_style(0, 3, 1).unwrap();
            assert_eq!(styled_blank.font.color, Color::Rgb("#000000".into()));
            assert_eq!(styled_blank.fill.color, Color::Rgb(format!("#{:06X}", parse_rgb(&theme.resolve(5, -0.25)).unwrap())));
            assert!(styled_blank.border.diagonal_down && !styled_blank.border.diagonal_up);
            assert_eq!(styled_blank.border.diagonal.as_ref().unwrap().color, Color::None);
            assert_eq!(current.model.get_cell_style(0, 3, 3).unwrap().font.color, Color::None);
            for (i, style) in variants.iter().enumerate() {
                assert_eq!(current.model.get_cell_style(0, 6 + i as i32 * 2, 1).unwrap().border.left.unwrap().style, *style, "pass {pass}, border {i}");
            }
            assert_eq!(current.model.get_cell_content(0, 1, 2).unwrap(), "=A1+3");
            assert_eq!(current.model.get_formatted_cell_value(0, 1, 2).unwrap(), if pass == 0 { "7" } else { "12" });
            if pass == 0 {
                current.model.set_user_input(0, 1, 1, "9").unwrap();
                current.model.evaluate();
                assert_eq!(current.model.get_formatted_cell_value(0, 1, 2).unwrap(), "12");
                current = Workbook::open(&current.save(FileKind::Xls).unwrap(), FileKind::Xls, "pass2").unwrap();
            } else if pass == 1 {
                current = Workbook::open(&current.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "xlsx").unwrap();
            }
        }
    }

    #[test]
    fn xls_styles_round_trip() {
        let mut w = Workbook::new("t");
        w.fill(0, &[vec!["名称".into(), "数量".into()], vec!["a".into(), "0.5".into()]]).unwrap();
        let mut st = Style::default();
        st.font.b = true;
        st.num_fmt = "0%".into();
        st.alignment = Some(Alignment { horizontal: Ha::Center, vertical: Va::Center, wrap_text: true });
        w.model.set_selected_cell(2, 1).unwrap();
        w.model.on_paste_styles(&[vec![st]]).unwrap();
        w.model.set_selected_cell(2, 2).unwrap();
        let mut s2 = Style::default();
        s2.num_fmt = "0%".into();
        w.model.on_paste_styles(&[vec![s2]]).unwrap();
        let bytes = w.save(FileKind::Xls).unwrap();
        let _ = std::fs::write("/tmp/po-styles.xls", &bytes); // handy UI fixture
        let w2 = Workbook::open(&bytes, FileKind::Xls, "t").unwrap();
        let got = w2.model.get_cell_style(0, 2, 1).unwrap();
        assert!(got.font.b, "{got:?}");
        assert_eq!(got.num_fmt, "0%");
        assert!(got.alignment.as_ref().is_some_and(|a| a.horizontal == Ha::Center && a.wrap_text));
        assert_eq!(w2.model.get_cell_style(0, 2, 2).unwrap().num_fmt, "0%");
        // Export to xlsx: formats still there and readable by calamine's style pass.
        let xlsx = w2.save(FileKind::Xlsx).unwrap();
        let pkg = pureoffice_opc::Package::read(&xlsx).unwrap();
        let styles = pkg.text("xl/styles.xml").unwrap();
        assert!(styles.contains("formatCode=\"0%\"") || styles.contains("numFmtId=\"9\""), "{styles}");
        let w3 = Workbook::open(&xlsx, FileKind::Xlsx, "t").unwrap();
        assert!(w3.model.get_cell_style(0, 2, 1).unwrap().font.b);
        assert_eq!(w3.model.get_cell_style(0, 2, 1).unwrap().num_fmt, "0%");
    }

    fn globals_from_xls(bytes: &[u8]) -> Globals {
        let cfb = Cfb::open(bytes).unwrap();
        let stream = cfb.stream("Workbook").or_else(|| cfb.stream("Book")).unwrap();
        parse_globals(&stream)
    }

    #[test]
    fn xls_standard_font_slots_and_xf_attributes_are_independent() {
        let mut raw = vec![];
        for (italic, bold) in [(0, 400), (0, 700), (2, 400), (2, 700)] {
            rec(&mut raw, 0x0031, &font(240, italic, bold, 0x7FFF, "Arial"));
        }
        let mut cjk = font(440, 0x0C, 700, 0x7FFF, "宋体");
        cjk[10] = 1;
        cjk[11] = 3;
        rec(&mut raw, 0x0031, &cjk);
        for _ in 0..15 {
            rec(&mut raw, 0x00E0, &xf(0, 0, true, 0x20, 0, 0, 0, 0x20C0));
        }
        rec(&mut raw, 0x00E0, &xf(0, 0, false, 0x20, 0xFC, 0, 0, 0x20C0));
        rec(&mut raw, 0x00E0, &xf(5, 9, false, 0x20, 0x08, 0, 0, 0x20C0));

        let g = parse_globals(&raw);
        assert!(!g.legacy_pureoffice);
        assert_eq!(g.fonts.len(), 5);
        let st = to_style(&g, 16).unwrap();
        assert_eq!(st.font.name, "宋体");
        assert_eq!(st.font.sz, 22);
        assert_eq!(st.font.family, 3);
        assert!(st.font.b && st.font.u && st.font.strike);
        assert_eq!(st.num_fmt, "general", "{st:?}");
    }

    #[test]
    fn xls_number_format_inheritance_checks_cell_and_parent_flags() {
        let mut raw=vec![];rec(&mut raw,0x041E,&format_record(165,"yyyy-mm-dd"));
        for i in 0..16 {let(ifmt,atr)=if i==0 {(165,0)}else if i==1 {(164,0x04)}else {(164,0)};rec(&mut raw,0x00E0,&xf(0,ifmt,true,0x20,atr,0,0,0));}
        rec(&mut raw,0x00E0,&cell_xf(1,0,0));
        rec(&mut raw,0x00E0,&cell_xf(1,1,0));
        rec(&mut raw,0x00E0,&cell_xf(1,0,0x04));
        rec(&mut raw,0x00E0,&cell_xf(1,30,0));
        rec(&mut raw,0x00E0,&cell_xf(1,16,0));
        let g=parse_globals(&raw);
        assert_eq!(to_style(&g,16).unwrap().num_fmt,"yyyy-mm-dd");
        assert_eq!(to_style(&g,17).unwrap().num_fmt,"0");
        assert_eq!(to_style(&g,18).unwrap().num_fmt,"0");
        assert_eq!(to_style(&g,19).unwrap().num_fmt,"0");
        assert_eq!(to_style(&g,20).unwrap().num_fmt,"0");
    }

    #[test]
    fn xls_default_and_custom_fonts_survive_two_xls_passes_and_xlsx() {
        let mut w = Workbook::new("font styles");
        let mut default = Style::default();
        default.font.name = "Arial".into();
        default.font.sz = 14;
        default.font.family = 2;
        set_default_style(&mut w, &default);
        w.model.set_user_input(0, 1, 1, "1.25").unwrap();
        w.model.set_user_input(0, 1, 2, "=A1*2").unwrap();
        w.model.set_user_input(0, 1, 3, "7").unwrap();
        w.model.set_user_input(0, 3, 1, "'0012").unwrap();

        let mut cjk = Style::default();
        cjk.font.name = "宋体".into();
        cjk.font.family = 3;
        cjk.font.sz = 22;
        cjk.font.b = true;
        cjk.font.i = true;
        cjk.font.u = true;
        cjk.font.strike = true;
        cjk.num_fmt = "0.00 \"USD\"".into();
        cjk.alignment = Some(Alignment { horizontal: Ha::Center, vertical: Va::Center, wrap_text: true });
        paste_style(&mut w, 1, 3, cjk);

        let mut blank = Style::default();
        blank.font.name = "Courier New".into();
        blank.font.sz = 18;
        paste_style(&mut w, 2, 1, blank);

        let first = w.save(FileKind::Xls).unwrap();
        let raw = globals_from_xls(&first);
        assert_eq!(raw.fonts.len(), 6);
        assert_eq!(raw.fonts[0].name, "Arial");
        assert_eq!(raw.fonts[0].sz, 14);
        assert!(!raw.fonts[0].b && !raw.fonts[0].i);
        assert!(raw.fonts[1].b && !raw.fonts[1].i);
        assert!(!raw.fonts[2].b && raw.fonts[2].i);
        assert!(raw.fonts[3].b && raw.fonts[3].i);
        assert_eq!(raw.fonts[4].name, "宋体");
        assert_eq!(raw.fonts[4].family, 3);
        assert_eq!(raw.fonts[4].sz, 22);
        assert!(raw.fonts[4].b && raw.fonts[4].i && raw.fonts[4].u && raw.fonts[4].strike);
        assert_eq!(raw.fonts[4].raw[10], 1);
        let font_flags = u16::from_le_bytes(raw.fonts[4].raw[2..4].try_into().unwrap());
        assert_eq!(font_flags & 0x04, 0x04);
        assert_eq!(raw.fonts[5].name, "Courier New");
        assert_eq!(raw.fonts[5].sz, 18);
        assert_eq!(raw.xfs[15].atr, 0xFC);
        assert_eq!(raw.xfs[16].ifnt, 5);
        assert_ne!(raw.xfs[16].ifnt, 4);
        assert_eq!(raw.xfs[16].atr, 0xFC);
        assert_eq!(raw.xfs[17].ifnt, 6);
        assert_eq!(raw.xfs[17].atr, 0xFC);

        let mut second = Workbook::open(&first, FileKind::Xls, "second").unwrap();
        let check_styles = |w: &Workbook| {
            let normal = w.model.get_cell_style(0, 1, 1).unwrap();
            assert_eq!(normal.font.name, "Arial");
            assert_eq!(normal.font.sz, 14);
            let untouched = w.model.get_cell_style(0, 10, 10).unwrap();
            assert_eq!(untouched.font.name, "Arial");
            assert_eq!(untouched.font.sz, 14);
            assert_eq!(w.model.get_cell_style(0, 3, 1).unwrap().font.name, "Arial");
            assert_eq!(w.model.get_model().get_cell_value_by_index(0, 3, 1).unwrap(), crate::calc::cell::CellValue::String("0012".into()));

            let custom = w.model.get_cell_style(0, 1, 3).unwrap();
            assert_eq!(custom.font.name, "宋体");
            assert_eq!(custom.font.family, 3);
            assert_eq!(custom.font.sz, 22);
            assert!(custom.font.b && custom.font.i && custom.font.u && custom.font.strike);
            assert_eq!(custom.num_fmt, "0.00 \"USD\"");
            assert!(custom.alignment.as_ref().is_some_and(|a| a.horizontal == Ha::Center && a.vertical == Va::Center && a.wrap_text));

            let blank = w.model.get_cell_style(0, 2, 1).unwrap();
            assert_eq!(blank.font.name, "Courier New");
            assert_eq!(blank.font.sz, 18);
            assert_eq!(w.model.get_cell_content(0, 2, 1).unwrap(), "");
        };
        check_styles(&second);
        assert_eq!(second.model.get_formatted_cell_value(0, 1, 2).unwrap(), "2.5");
        second.model.set_user_input(0, 1, 1, "3").unwrap();
        second.model.evaluate();
        assert_eq!(second.model.get_formatted_cell_value(0, 1, 2).unwrap(), "6");

        let second_xls = second.save(FileKind::Xls).unwrap();
        let third = Workbook::open(&second_xls, FileKind::Xls, "third").unwrap();
        check_styles(&third);
        assert_eq!(third.model.get_formatted_cell_value(0, 1, 2).unwrap(), "6");
        let xlsx = third.save(FileKind::Xlsx).unwrap();
        let fourth = Workbook::open(&xlsx, FileKind::Xlsx, "fourth").unwrap();
        check_styles(&fourth);
        assert_eq!(fourth.model.get_formatted_cell_value(0, 1, 2).unwrap(), "6");
    }

    #[test]
    fn xls_frozen_legacy_fonts_keep_known_cell_styles_when_converted() {
        let bytes = include_bytes!("../tests/fixtures/legacy-fonts.xls");
        assert!(globals_from_xls(bytes).legacy_pureoffice);
        let legacy = Workbook::open(bytes, FileKind::Xls, "legacy").unwrap();
        let assert_cells = |w: &Workbook| {
            assert_eq!(w.model.get_cell_content(0, 1, 1).unwrap(), "名称");
            assert_eq!(w.model.get_cell_content(0, 1, 2).unwrap(), "数量");
            assert_eq!(w.model.get_cell_content(0, 2, 1).unwrap(), "a");
            assert!(w.model.get_cell_style(0, 2, 1).unwrap().font.b);
            assert_eq!(w.model.get_cell_style(0, 2, 1).unwrap().font.sz, 12);
            assert_eq!(w.model.get_cell_style(0, 2, 1).unwrap().num_fmt, "0%");
            assert!(w.model.get_cell_style(0, 2, 1).unwrap().alignment.as_ref().is_some_and(|a| a.horizontal == Ha::Center && a.wrap_text));
            assert_eq!(w.model.get_cell_content(0, 2, 2).unwrap(), "0.5");
            assert_eq!(w.model.get_formatted_cell_value(0, 2, 2).unwrap(), "50%");
            assert_eq!(w.model.get_cell_style(0, 2, 2).unwrap().num_fmt, "0%");
        };
        assert_cells(&legacy);
        let converted = legacy.save(FileKind::Xls).unwrap();
        let reopened = Workbook::open(&converted, FileKind::Xls, "converted").unwrap();
        assert_cells(&reopened);
    }

    #[test]
    fn xls_row_heights_hidden_rows_and_empty_row_metadata_survive() {
        let mut w = Workbook::new("row layout");
        let factor = crate::calc::ROW_HEIGHT_FACTOR;
        w.model.set_user_input(0, 1, 1, "visible").unwrap();
        w.model.set_user_input(0, 3, 1, "hidden").unwrap();
        w.model.set_user_input(0, 6, 1, "9").unwrap();
        for (row, height) in [(1, 48.), (2, 32.), (3, 24.), (4, 0.), (65536, 31.25)] {
            w.model.set_rows_height(0, row, row, height * factor).unwrap();
        }
        w.model.set_rows_hidden(0, 3, 3, true).unwrap();
        let bytes = w.save(FileKind::Xls).unwrap();
        assert!(bytes.len() < 16_384);
        let cfb = Cfb::open(&bytes).unwrap();
        let stream = cfb.stream("Workbook").unwrap();
        let globals = parse_globals(&stream);
        let parsed = parse_sheet(&stream[globals.sheet_offsets[0] as usize..]);
        assert!(parsed.heights.contains(&(1, 960, false, true)));
        assert!(parsed.heights.contains(&(2, 640, false, true)));
        assert!(parsed.heights.contains(&(3, 480, true, true)));
        assert!(parsed.heights.contains(&(4, 320, true, true)));
        assert!(parsed.heights.contains(&(6, 320, false, false)));
        assert!(parsed.heights.contains(&(65536, 625, false, true)));
        assert_eq!(parsed.cells.len(), 3);
        let mut back = Workbook::open(&bytes, FileKind::Xls, "rows").unwrap();
        for kind in [FileKind::Xls, FileKind::Xlsx] {
            assert_eq!(back.model.get_row_height(0, 1).unwrap(), 48. * factor);
            assert_eq!(back.model.get_row_height(0, 2).unwrap(), 32. * factor);
            assert_eq!(back.model.get_row_height(0, 65536).unwrap(), 31.25 * factor);
            assert!(back.model.get_model().is_row_hidden(0, 3).unwrap());
            assert!(back.model.get_model().is_row_hidden(0, 4).unwrap());
            let row = back.model.get_model().workbook.worksheets[0].rows.iter().find(|row| row.r == 3).unwrap();
            assert_eq!(row.height, 24.);
            let row = back.model.get_model().workbook.worksheets[0].rows.iter().find(|row| row.r == 6).unwrap();
            assert!(!row.custom_height);
            assert_eq!(back.model.get_cell_content(0, 3, 1).unwrap(), "hidden");
            back = Workbook::open(&back.save(kind).unwrap(), kind, "next").unwrap();
        }
        assert_eq!(back.model.get_row_height(0, 1).unwrap(), 48. * factor);
        assert!(back.model.get_model().is_row_hidden(0, 3).unwrap());
    }
}
