//! 另存为 Excel 97–2003 (.xls, BIFF8). Writes every sheet's values
//! (numbers, text, booleans), formulas compiled to BIFF8 tokens with their
//! cached results (ones [`crate::xls_formula`] cannot express are written
//! as values), bold /
//! italic / size, built-in and custom number formats, column widths, frozen
//! panes and merged ranges, in the record sequence Excel 97 itself writes.

use crate::Workbook;
use ironcalc::base::cell::CellValue;
use std::collections::HashMap;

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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontKey {
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    /// Twips.
    height: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct XfKey {
    font: u16,
    fmt: u16,
    align: u8,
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
    Some(match f {
        "" | "general" | "General" => 0,
        "0" => 1,
        "0.00" => 2,
        "#,##0" => 3,
        "#,##0.00" => 4,
        "0%" => 9,
        "0.00%" => 10,
        "0.00E+00" => 11,
        "m/d/yy" | "m/d/yyyy" => 14,
        "@" => 49,
        _ => return None,
    })
}

pub fn export(w: &Workbook) -> Vec<u8> {
    let m = &w.model;
    let names = w.sheet_names();
    let mut fonts: Vec<FontKey> = vec![FontKey { bold: false, italic: false, strike: false, underline: false, height: 220 }];
    let mut font_ix: HashMap<FontKey, u16> = HashMap::new();
    font_ix.insert(fonts[0], 0);
    let mut formats: Vec<(u16, String)> = vec![];
    let mut xfs: Vec<XfKey> = vec![XfKey { font: 0, fmt: 0, align: 0x20 }];
    let mut xf_ix: HashMap<XfKey, u16> = HashMap::new();
    xf_ix.insert(xfs[0], 15);
    let mut strings: Vec<String> = vec![];
    let mut string_ix: HashMap<String, u32> = HashMap::new();
    let mut total_strings = 0u32;
    // Sheet bodies first (they decide the fonts, formats and strings).
    let mut sheets: Vec<Vec<u8>> = vec![];
    for (si, _) in names.iter().enumerate() {
        let sheet = si as u32;
        let (rows, cols) = w.used(sheet);
        let mut body = vec![];
        let mut cells = vec![];
        for r in 1..=rows {
            for c in 1..=cols {
                let v = m.get_model().get_cell_value_by_index(sheet, r, c).unwrap_or(CellValue::None);
                let style = m.get_cell_style(sheet, r, c).ok();
                let styled = style.as_ref().is_some_and(|s| s.font.b || s.font.i || s.font.u || s.font.strike || (s.font.sz != 11 && s.font.sz > 0) || s.num_fmt != "general" || s.alignment.is_some());
                if matches!(v, CellValue::None) && !styled {
                    continue;
                }
                let xf = match &style {
                    Some(s) if styled => {
                        let fk = FontKey { bold: s.font.b, italic: s.font.i, strike: s.font.strike, underline: s.font.u, height: (s.font.sz.max(1) * 20) as u16 };
                        let font = *font_ix.entry(fk).or_insert_with(|| {
                            fonts.push(fk);
                            // Font record position 4 is a dummy Excel
                            // never references: ours live at 5+ (k + 4).
                            let i = fonts.len() as u16 - 1;
                            if i == 0 { 0 } else { i + 4 }
                        });
                        let fmt = builtin_fmt(&s.num_fmt).unwrap_or_else(|| match formats.iter().find(|f| f.1 == s.num_fmt) {
                            Some(f) => f.0,
                            None => {
                                let id = 164 + formats.len() as u16;
                                formats.push((id, s.num_fmt.clone()));
                                id
                            }
                        });
                        use ironcalc::base::types::HorizontalAlignment as H;
                        let h = match s.alignment.as_ref().map(|a| a.horizontal.clone()) { Some(H::Left) => 1, Some(H::Center) => 2, Some(H::Right) => 3, _ => 0 };
                        let wrap = if s.alignment.as_ref().is_some_and(|a| a.wrap_text) { 0x08 } else { 0 };
                        let key = XfKey { font, fmt, align: 0x20 | h | wrap };
                        *xf_ix.entry(key).or_insert_with(|| {
                            xfs.push(key);
                            15 + xfs.len() as u16 - 1
                        })
                    }
                    _ => 15,
                };
                let (rw, col) = ((r - 1) as u16, (c - 1) as u16);
                let mut head = vec![];
                head.extend_from_slice(&rw.to_le_bytes());
                head.extend_from_slice(&col.to_le_bytes());
                head.extend_from_slice(&xf.to_le_bytes());
                let content = m.get_cell_content(sheet, r, c).unwrap_or_default();
                if let Some(rgce) = content.starts_with('=').then(|| crate::xls_formula::compile(&content, &names)).flatten() {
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
        if si == 0 {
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
        let merges = m.get_merged_cells(sheet).unwrap_or_default();
        if !merges.is_empty() {
            let mut mc = (merges.len().min(1026) as u16).to_le_bytes().to_vec();
            for g in merges.iter().take(1026) {
                // Ref8: first row, last row, first column, last column (0-based).
                for v in [g.row - 1, g.row + g.height - 2, g.column - 1, g.column + g.width - 2] {
                    mc.extend_from_slice(&(v.max(0) as u16).to_le_bytes());
                }
            }
            rec(&mut body, 0x00E5, &mc);
        }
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
    rec(&mut g, 0x003D, &[0x68, 0x01, 0x0E, 0x01, 0x5C, 0x3A, 0xBE, 0x23, 0x38, 0, 0, 0, 0, 0, 0x01, 0, 0x58, 0x02]);
    rec(&mut g, 0x0022, &[0, 0]);
    rec(&mut g, 0x000E, &[1, 0]);
    rec(&mut g, 0x01B7, &[0, 0]);
    rec(&mut g, 0x00DA, &[0, 0]);
    let font_rec = |f: &FontKey| {
        let mut v = vec![];
        v.extend_from_slice(&f.height.to_le_bytes());
        let grbit: u16 = if f.italic { 0x02 } else { 0 } | if f.strike { 0x08 } else { 0 };
        v.extend_from_slice(&grbit.to_le_bytes());
        v.extend_from_slice(&0x7FFFu16.to_le_bytes());
        v.extend_from_slice(&(if f.bold { 700u16 } else { 400 }).to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&[if f.underline { 1 } else { 0 }, 0, 134, 0]);
        v.extend_from_slice(&ustr8("宋体"));
        v
    };
    // Fonts 0–4 are the default font (index 4 is a dummy no cell XF
    // references); ours occupy positions 5+.
    for _ in 0..5 {
        rec(&mut g, 0x0031, &font_rec(&fonts[0]));
    }
    for f in fonts.iter().skip(1) {
        rec(&mut g, 0x0031, &font_rec(f));
    }
    for (id, s) in &formats {
        let mut v = id.to_le_bytes().to_vec();
        v.extend_from_slice(&ustr16(s));
        rec(&mut g, 0x041E, &v);
    }
    let xf = |font: u16, fmt: u16, style: bool, align: u8| {
        let mut v = vec![];
        v.extend_from_slice(&font.to_le_bytes());
        v.extend_from_slice(&fmt.to_le_bytes());
        v.extend_from_slice(&(if style { 0xFFF5u16 } else { 0x0001 }).to_le_bytes());
        v.extend_from_slice(&[align, 0, 0, if style { 0 } else { 0x3F }]); // fAtr* all set: we own num/fnt/alc/bdr/pat/pro
        v.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        v.extend_from_slice(&0x20C0u16.to_le_bytes());
        v
    };
    for _ in 0..15 {
        rec(&mut g, 0x00E0, &xf(0, 0, true, 0x20));
    }
    for k in &xfs {
        rec(&mut g, 0x00E0, &xf(k.font, k.fmt, false, k.align));
    }
    rec(&mut g, 0x0293, &[0x00, 0x80, 0x00, 0xFF]);
    rec(&mut g, 0x0160, &[1, 0]);
    // BOUNDSHEET offsets are filled in once the globals' length is known.
    let bs_at: Vec<usize> = names
        .iter()
        .map(|n| {
            let at = g.len() + 4;
            let mut v = vec![0, 0, 0, 0, 0, 0];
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
    let mut es = (names.len() as u16).to_le_bytes().to_vec();
    for i in 0..names.len() as u16 {
        es.extend_from_slice(&0u16.to_le_bytes());
        es.extend_from_slice(&i.to_le_bytes());
        es.extend_from_slice(&i.to_le_bytes());
    }
    rec(&mut g, 0x0017, &es);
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
    let mut c = cfb::CompoundFile::create_with_version(cfb::Version::V3, std::io::Cursor::new(vec![])).expect("cfb");
    if let Ok(mut s) = c.create_stream("/Workbook") {
        use std::io::Write;
        let _ = s.write_all(&stream);
    }
    let _ = c.flush();
    c.into_inner().into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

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
        let bytes = export(&w);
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
        let bytes = export(&w);
        let r = Workbook::open(&bytes, FileKind::Xls, "f").unwrap();
        for (i, f) in cases.iter().enumerate() {
            let row = i as i32 + 1;
            let got = r.model.get_cell_content(0, row, 3).unwrap();
            assert!(got.starts_with('='), "{f} came back as {got}");
            assert_eq!(r.model.get_formatted_cell_value(0, row, 3).unwrap(), w.model.get_formatted_cell_value(0, row, 3).unwrap(), "{f} → {got}");
        }
        assert_eq!(r.model.get_cell_content(0, 10, 3).unwrap(), "7");
    }
}
