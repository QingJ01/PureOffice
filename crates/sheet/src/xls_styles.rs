//! Cell styles for .xls / .et (BIFF8) input: calamine keeps only each
//! XF's number-format id, so we re-read the `Workbook` stream ourselves —
//! globals FONT / FORMAT / XF / PALETTE, then every sheet's ROW / COLINFO
//! and per-cell ixfe — and stamp matching IronCalc [`Style`]s. Priority is
//! cell xf > row xf (ghost) > column xf; XFs with fStyle=1 are style
//! parents, merged in where a cell XF's fAtr* bit is clear.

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

/// The BIFF8 default palette (ICV 8–63); 0-7 alias 8-15.
const PALETTE: [u32; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080,
    0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF,
    0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF,
    0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300,
    0x993300, 0x993366, 0x333399, 0x333333,
];

/// icv 0/64/65/32767 are "unspecified"/system colors; 8-63 index `pal`.
fn color(pal: &[u32; 56], icv: u16) -> Color {
    match icv {
        0 | 64 | 65 | 32767 => Color::None,
        i => {
            let i = if i < 8 { i + 8 } else { i };
            pal.get(i as usize - 8).map(|rgb| Color::Rgb(format!("#{rgb:06X}"))).unwrap_or(Color::None)
        }
    }
}

#[derive(Clone, Default)]
struct RawFont {
    sz: i32,
    b: bool,
    i: bool,
    u: bool,
    strike: bool,
    icv: u16,
    family: i32,
    name: String,
}

#[derive(Clone, Default)]
struct RawXf {
    style: bool,
    ifnt: u16,
    ifmt: u16,
    parent: u16,
    atr_fmt: bool,
    atr_font: bool,
    atr_align: bool,
    atr_border: bool,
    atr_fill: bool,
    alc: u8,
    alc_v: u8,
    wrap: bool,
    dg: [u8; 4],
    icv_b: [u16; 4],
    fls: u8,
    icv_fore: u16,
    icv_back: u16,
}

/// XF/CellXF/StyleXF share the same 20-byte layout (BIFF8): byte 9 is the
/// fAtr* opt-out flags (unused on style XFs — safe to read), the border
/// and fill blocks are packed u32s at 10 and 14, colors a u16 at 18.
fn parse_xf(d: &[u8]) -> RawXf {
    let flags = u16_at(d, 4);
    let atr = d.get(9).copied().unwrap_or(0);
    let (bd, fl) = (u32_at(d, 10), u32_at(d, 14));
    RawXf {
        ifnt: u16_at(d, 0),
        ifmt: u16_at(d, 2),
        style: flags & 0x04 != 0,
        parent: flags >> 4,
        atr_fmt: atr & 0x01 != 0,
        atr_font: atr & 0x02 != 0,
        atr_align: atr & 0x04 != 0,
        atr_border: atr & 0x08 != 0,
        atr_fill: atr & 0x10 != 0,
        alc: d[6] & 0x07,
        wrap: d[6] & 0x08 != 0,
        alc_v: (d[6] >> 4) & 0x07,
        dg: [(bd & 0x0F) as u8, ((bd >> 4) & 0x0F) as u8, ((bd >> 8) & 0x0F) as u8, ((bd >> 12) & 0x0F) as u8],
        icv_b: [((bd >> 16) & 0x7F) as u16, ((bd >> 23) & 0x7F) as u16, (fl & 0x7F) as u16, ((fl >> 7) & 0x7F) as u16],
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
}

fn parse_globals(b: &[u8]) -> Globals {
    let mut g = Globals { fonts: vec![], fmt: HashMap::new(), xfs: vec![], pal: PALETTE, sheet_offsets: vec![] };
    for (id, d) in records(b) {
        match id {
            0x0031 | 0x0231 => {
                // FONT (BIFF8) / FONT2 also stores cch + grbit name.
                // FONT: dyHeight grbit icv bls sss | uls family charset _ | name
                let flags = u16_at(d, 2);
                g.fonts.push(RawFont {
                    sz: (u16_at(d, 0) / 20).max(1) as i32,
                    i: flags & 0x02 != 0,
                    strike: flags & 0x08 != 0,
                    b: u16_at(d, 6) >= 700,
                    icv: u16_at(d, 4),
                    u: d.get(10).is_some_and(|&u| u != 0),
                    family: (d.get(11).copied().unwrap_or(0) as i32).min(5),
                    name: unicode_string(&d[14..], 1),
                });
            }
            0x041E => {
                g.fmt.insert(u16_at(d, 0), unicode_string(&d[2..], 2));
            }
            0x00E0 => g.xfs.push(parse_xf(d)),
            0x0092 => {
                let n = u16_at(d, 0) as usize;
                for (i, c) in d[2..].as_chunks::<4>().0.iter().take(n).enumerate().take(56) {
                    g.pal[i] = u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2]);
                }
            }
            0x0085 => g.sheet_offsets.push(u32_at(d, 0)),
            0x000A => break,
            _ => {}
        }
    }
    g
}

/// One sheet substream: explicit (cell → ixfe), ghost row xfs, column
/// defaults and column widths.
fn parse_sheet(b: &[u8]) -> (HashMap<(i32, i32), u16>, HashMap<i32, u16>, Vec<(i32, i32, u16, u16)>) {
    let mut cells = HashMap::new();
    let mut rows = HashMap::new();
    let mut cols = vec![]; // (first, last, ixfe, width in 1/256 char)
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
                // ROW: fGhostDirty (grbit bit 7) + row default ixfe (bits
                // 28..40 of the u32 at 12) style cells with no record.
                let g2 = u32_at(d, 12);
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
    (cells, rows, cols)
}

/// xf → [`Style`]; a clear fAtr* bit inherits that block from the parent
/// style XF (ixfParent), one level deep like Excel.
fn to_style(g: &Globals, ix: u16) -> Option<Style> {
    let x = g.xfs.get(ix as usize)?;
    if x.style {
        return None;
    }
    let p = (x.parent != 0xFFF).then(|| g.xfs.get(x.parent as usize)).flatten();
    let pick = |atr: bool| !atr && p.is_some();
    let ifnt = if pick(x.atr_font) { p.map_or(x.ifnt, |p| p.ifnt) } else { x.ifnt };
    let ifmt = if pick(x.atr_fmt) { p.map_or(x.ifmt, |p| p.ifmt) } else { x.ifmt };
    let f = g.fonts.get(ifnt as usize).or_else(|| g.fonts.first()).cloned().unwrap_or_default();
    let num_fmt = g.fmt.get(&ifmt).cloned().unwrap_or_else(|| crate::calc::number_format::get_num_fmt(ifmt as i32, &[]));
    let (alc, alc_v, wrap) = if pick(x.atr_align) { p.map_or((x.alc, x.alc_v, x.wrap), |p| (p.alc, p.alc_v, p.wrap)) } else { (x.alc, x.alc_v, x.wrap) };
    let (dg, icv_b) = if pick(x.atr_border) { p.map_or((x.dg, x.icv_b), |p| (p.dg, p.icv_b)) } else { (x.dg, x.icv_b) };
    let (fls, fore, back) = if pick(x.atr_fill) { p.map_or((x.fls, x.icv_fore, x.icv_back), |p| (p.fls, p.icv_fore, p.icv_back)) } else { (x.fls, x.icv_fore, x.icv_back) };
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
        num_fmt: num_fmt.to_lowercase(),
        alignment,
        font: Font {
            strike: f.strike,
            u: f.u,
            b: f.b,
            i: f.i,
            sz: f.sz.max(1),
            color: color(&g.pal, f.icv),
            name: if f.name.is_empty() { "Calibri".into() } else { f.name },
            family: if f.family == 0 { 2 } else { f.family },
            scheme: FontScheme::Minor,
        },
        fill: Fill { color: fill_color },
        border: Border {
            left: border_item(dg[0], color(&g.pal, icv_b[0])),
            right: border_item(dg[1], color(&g.pal, icv_b[1])),
            top: border_item(dg[2], color(&g.pal, icv_b[2])),
            bottom: border_item(dg[3], color(&g.pal, icv_b[3])),
            ..Border::default()
        },
        quote_prefix: false,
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

/// Stamp BIFF8 styles + column widths from `bytes` into the loaded model.
pub fn apply(w: &mut Workbook, bytes: &[u8]) -> Result<(), Error> {
    let Some(c) = Cfb::open(bytes) else { return Ok(()) };
    let Some(stream) = c.stream("Workbook").or_else(|| c.stream("Book")) else { return Ok(()) };
    let g = parse_globals(&stream);
    if g.xfs.is_empty() {
        return Ok(());
    }
    let sheets = w.model.get_worksheets_properties().len();
    let mut styles: HashMap<u16, Style> = HashMap::new();
    // ixfe 15 is the "Normal" cell xf real files stamp everywhere;
    // painting default styles cell by cell is pure noise.
    let mut style_of = |g: &Globals, ix: u16| {
        if ix == 15 || ix == 0xFFF || g.xfs.get(ix as usize).is_none_or(|x| x.style) {
            return None;
        }
        let st = styles.entry(ix).or_insert_with(|| to_style(g, ix).unwrap_or_default());
        if st == &Style::default() { None } else { Some(st.clone()) }
    };
    for (si, &off) in g.sheet_offsets.iter().enumerate().take(sheets) {
        let Some(body) = stream.get(off as usize..) else { continue };
        let sheet = si as u32;
        if w.model.set_selected_sheet(sheet).is_err() {
            continue;
        }
        let (cells, rows, cols) = parse_sheet(body);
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

    fn font(h: u16, grbit: u16, bold: u16, icv: u16, name: &str) -> Vec<u8> {
        let mut v = vec![];
        v.extend_from_slice(&h.to_le_bytes());
        v.extend_from_slice(&grbit.to_le_bytes());
        v.extend_from_slice(&icv.to_le_bytes());
        v.extend_from_slice(&bold.to_le_bytes());
        v.extend_from_slice(&[0, 0, 0, 1, 0, 0]); // sss, uls, family, charset, reserved
        v.push(name.len() as u8);
        v.push(1);
        v.extend_from_slice(name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>().as_slice());
        v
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
        rec(&mut g, 0x00E0, &xf(0, 9, false, 0x32, 0x1F, bd, fl, (10u16) | (64 << 7)));
        let gl = parse_globals(&g);
        assert_eq!(gl.fonts.len(), 1);
        let st = to_style(&gl, 15).unwrap();
        assert!(st.font.b && st.font.i && st.font.name == "黑体" && st.font.sz == 12, "{st:?}");
        assert_eq!(st.num_fmt, "0%");
        assert!(st.alignment.as_ref().is_some_and(|a| a.horizontal == Ha::Center));
        assert!(matches!(st.fill.color, Color::Rgb(_)));
        assert!(st.border.left.is_some() && st.border.bottom.is_some());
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
}
