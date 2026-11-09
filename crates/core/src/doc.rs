//! Word 97–2003 binary documents (.doc, and WPS's .wps which shares the
//! format), read per [MS-DOC]: the text through the piece table, character
//! formatting from the CHPX FKPs (bold, italic, underline, strike, size),
//! paragraph style and justification from the PAPX FKPs (headings by the
//! built-in heading styles), tables from cell and row marks, and field
//! results without their codes. Pictures and drawings are dropped.

use crate::model::*;

#[derive(Debug)]
pub enum Error {
    NotDoc,
    Encrypted,
    Corrupt(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotDoc => write!(f, "not a Word 97–2003 document"),
            Error::Encrypted => write!(f, "the document is password protected"),
            Error::Corrupt(w) => write!(f, "damaged Word document ({w})"),
        }
    }
}

impl std::error::Error for Error {}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}


/// Character properties we model, from a CHPX grpprl.
#[derive(Clone, Copy, Default, PartialEq)]
struct Chp {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    /// Half-points; 0 = unset.
    hps: u16,
    vanish: bool,
}

#[derive(Clone, Copy, Default)]
struct Pap {
    istd: u16,
    jc: u8,
    in_table: bool,
    ttp: bool,
}

/// Operand size of a sprm (MS-DOC 2.2.5.1: spra in bits 13–15).
fn sprm_len(sprm: u16, rest: &[u8]) -> usize {
    match sprm >> 13 {
        0 | 1 => 1,
        2 | 4 | 5 => 2,
        3 => 4,
        7 => 3,
        // Variable: the first operand byte is the size (sprmTDefTable and
        // sprmPChgTabs use a 2-byte size).
        _ => match sprm {
            0xD608 => u16_at(rest, 0).map(|n| n as usize + 1).unwrap_or(rest.len()),
            0xC615 => rest.first().map(|&n| if n == 255 { rest.len() } else { n as usize + 1 }).unwrap_or(0),
            _ => rest.first().map(|&n| n as usize + 1).unwrap_or(0),
        },
    }
}

fn each_sprm(grpprl: &[u8], mut f: impl FnMut(u16, &[u8])) {
    let mut i = 0;
    while i + 2 <= grpprl.len() {
        let sprm = u16::from_le_bytes([grpprl[i], grpprl[i + 1]]);
        i += 2;
        let n = sprm_len(sprm, &grpprl[i..]).min(grpprl.len() - i);
        f(sprm, &grpprl[i..i + n]);
        i += n;
    }
}

/// A toggle sprm value: 0 off, 1 on, 0x80/0x81 "same as / opposite of style"
/// (styles are not resolved, so treat 0x81 as on).
fn toggle(v: &[u8]) -> bool {
    matches!(v.first(), Some(1) | Some(0x81))
}

fn chp_of(grpprl: &[u8]) -> Chp {
    let mut c = Chp::default();
    each_sprm(grpprl, |sprm, v| match sprm {
        0x0835 => c.bold = toggle(v),
        0x0836 => c.italic = toggle(v),
        0x0837 | 0x2A53 => c.strike = toggle(v) || c.strike,
        0x083C => c.vanish = toggle(v),
        0x2A3E => c.underline = v.first().is_some_and(|&u| u != 0),
        0x4A43 => c.hps = u16_at(v, 0).unwrap_or(0),
        _ => {}
    });
    c
}

/// (fc_start, fc_end, props) runs from a bin table of FKPs.
fn fkp_runs<T: Copy>(word: &[u8], table: &[u8], fc: u32, lcb: u32, papx: bool, mut parse: impl FnMut(&[u8], &[u8]) -> T) -> Vec<(u32, u32, T)> {
    let mut out = vec![];
    let Some(plc) = table.get(fc as usize..(fc + lcb) as usize) else { return out };
    if plc.len() < 4 {
        return out;
    }
    let n = (plc.len() - 4) / 8;
    for i in 0..n {
        let pn = u32_at(plc, (n + 1) * 4 + i * 4).unwrap_or(0) & 0x3FFFFF;
        let Some(page) = word.get(pn as usize * 512..pn as usize * 512 + 512) else { continue };
        let crun = page[511] as usize;
        for r in 0..crun {
            let (Some(a), Some(b)) = (u32_at(page, r * 4), u32_at(page, (r + 1) * 4)) else { break };
            let base = (crun + 1) * 4;
            let off = if papx { page.get(base + r * 13).copied() } else { page.get(base + r).copied() }.unwrap_or(0) as usize * 2;
            let props = if off == 0 {
                parse(&[], &[])
            } else if papx {
                // PapxInFkp: cb (0 → next byte is cb'), then istd + grpprl.
                let cb = page[off] as usize;
                let (start, len) = if cb == 0 { (off + 2, page.get(off + 1).copied().unwrap_or(0) as usize * 2) } else { (off + 1, cb * 2 - 1) };
                let data = page.get(start..(start + len).min(512)).unwrap_or(&[]);
                parse(data.get(..2).unwrap_or(&[]), data.get(2..).unwrap_or(&[]))
            } else {
                let cb = page[off] as usize;
                parse(&[], page.get(off + 1..(off + 1 + cb).min(512)).unwrap_or(&[]))
            };
            out.push((a, b, props));
        }
    }
    out
}

fn find<T: Copy + Default>(runs: &[(u32, u32, T)], fc: u32) -> T {
    match runs.binary_search_by(|r| if fc < r.0 { std::cmp::Ordering::Greater } else if fc >= r.1 { std::cmp::Ordering::Less } else { std::cmp::Ordering::Equal }) {
        Ok(i) => runs[i].2,
        Err(_) => T::default(),
    }
}

/// cp1252 bytes as Word stores "compressed" pieces (0x80–0x9F mapped).
fn compressed_char(b: u8) -> char {
    let buf = [b];
    let (t, _, _) = encoding_rs::WINDOWS_1252.decode(&buf);
    t.chars().next().unwrap_or('?')
}

pub fn import(bytes: &[u8]) -> Result<Document, Error> {
    let cfb = pureoffice_opc::cfb_read::Cfb::open(bytes).ok_or(Error::NotDoc)?;
    let word = cfb.stream("WordDocument").ok_or(Error::NotDoc)?;
    if u16_at(&word, 0) != Some(0xA5EC) {
        return Err(Error::NotDoc);
    }
    let flags = u16_at(&word, 0x0A).unwrap_or(0);
    if flags & 0x0100 != 0 {
        return Err(Error::Encrypted);
    }
    let table = cfb.stream(if flags & 0x0200 != 0 { "1Table" } else { "0Table" }).ok_or(Error::Corrupt("table stream"))?;
    // FIB: FibBase (32) | csw | fibRgW | cslw | fibRgLw | cbRgFcLcb | fibRgFcLcb.
    let csw = u16_at(&word, 32).ok_or(Error::Corrupt("fib"))? as usize;
    let lw = 34 + csw * 2;
    let cslw = u16_at(&word, lw).ok_or(Error::Corrupt("fib"))? as usize;
    let ccp_text = u32_at(&word, lw + 2 + 3 * 4).ok_or(Error::Corrupt("fib"))?;
    let fclcb = lw + 2 + cslw * 4 + 2;
    let pair = |i: usize| (u32_at(&word, fclcb + i * 8).unwrap_or(0), u32_at(&word, fclcb + i * 8 + 4).unwrap_or(0));
    let (fc_clx, lcb_clx) = pair(33);
    let (fc_chpx, lcb_chpx) = pair(12);
    let (fc_papx, lcb_papx) = pair(13);
    // Clx: Prc* then Pcdt.
    let clx = table.get(fc_clx as usize..(fc_clx + lcb_clx) as usize).ok_or(Error::Corrupt("clx"))?;
    let mut i = 0;
    while clx.get(i) == Some(&1) {
        i += 3 + u16_at(clx, i + 1).unwrap_or(0) as usize;
    }
    if clx.get(i) != Some(&2) {
        return Err(Error::Corrupt("piece table"));
    }
    let lcb = u32_at(clx, i + 1).unwrap_or(0) as usize;
    let plc = clx.get(i + 5..i + 5 + lcb).ok_or(Error::Corrupt("piece table"))?;
    let n = (lcb.saturating_sub(4)) / 12;
    let chpx = fkp_runs(&word, &table, fc_chpx, lcb_chpx, false, |_, g| chp_of(g));
    let papx = fkp_runs(&word, &table, fc_papx, lcb_papx, true, |istd, g| {
        let mut p = Pap { istd: u16_at(istd, 0).unwrap_or(0), ..Default::default() };
        each_sprm(g, |sprm, v| match sprm {
            0x2403 | 0x2461 => p.jc = v.first().copied().unwrap_or(0),
            0x2416 => p.in_table = toggle(v),
            0x2417 => p.ttp = toggle(v),
            _ => {}
        });
        p
    });
    // Walk the pieces: (char, its FC) for the main document text.
    let mut chars: Vec<(char, u32)> = Vec::with_capacity(ccp_text as usize);
    for k in 0..n {
        let (Some(cp0), Some(cp1)) = (u32_at(plc, k * 4), u32_at(plc, (k + 1) * 4)) else { break };
        if cp0 >= ccp_text {
            break;
        }
        let cp1 = cp1.min(ccp_text);
        let pcd = (n + 1) * 4 + k * 8;
        let fcv = u32_at(plc, pcd + 2).unwrap_or(0);
        let compressed = fcv & 0x4000_0000 != 0;
        let fc = fcv & 0x3FFF_FFFF;
        let count = (cp1 - cp0) as usize;
        if compressed {
            let start = (fc / 2) as usize;
            for j in 0..count {
                let Some(&b) = word.get(start + j) else { break };
                chars.push((compressed_char(b), (start + j) as u32));
            }
        } else {
            let u: Vec<u16> = (0..count).filter_map(|j| u16_at(&word, fc as usize + j * 2)).collect();
            for (j, ch) in char::decode_utf16(u.iter().copied()).enumerate() {
                chars.push((ch.unwrap_or('\u{fffd}'), fc + j as u32 * 2));
            }
        }
    }
    Ok(assemble(&chars, &chpx, &papx))
}

fn assemble(chars: &[(char, u32)], chpx: &[(u32, u32, Chp)], papx: &[(u32, u32, Pap)]) -> Document {
    let mut blocks: Vec<Block> = vec![];
    let mut para = RichText::default();
    // Field nesting: true while inside codes (between 0x13 and 0x14).
    let mut fields: Vec<bool> = vec![];
    let mut cell = String::new();
    let mut row: Vec<String> = vec![];
    let mut rows: Vec<Vec<String>> = vec![];
    let flush_table = |rows: &mut Vec<Vec<String>>, blocks: &mut Vec<Block>| {
        if !rows.is_empty() {
            blocks.push(crate::legacy::table_block(std::mem::take(rows)));
        }
    };
    for &(ch, fc) in chars {
        match ch {
            '\u{13}' => {
                fields.push(true);
                continue;
            }
            '\u{14}' => {
                if let Some(f) = fields.last_mut() {
                    *f = false;
                }
                continue;
            }
            '\u{15}' => {
                fields.pop();
                continue;
            }
            _ if fields.last() == Some(&true) => continue,
            _ => {}
        }
        let chp = find(chpx, fc);
        match ch {
            '\r' | '\u{0c}' => {
                let pap = find(papx, fc);
                if pap.in_table {
                    cell.push_str(&para.text);
                    cell.push('\n');
                    para = RichText::default();
                    continue;
                }
                flush_table(&mut rows, &mut blocks);
                let text = std::mem::take(&mut para);
                let kind = if (1..=9).contains(&pap.istd) { BlockKind::Heading { level: pap.istd.min(6) as u8, seq_auto: false } } else { BlockKind::Text };
                let mut b = Block::new(kind, text);
                b.align = match pap.jc { 1 => Align::Center, 2 => Align::Right, 3 | 4 => Align::Justify, _ => Align::Left };
                blocks.push(b);
            }
            '\u{07}' => {
                // Cell mark, or (on a TTP paragraph) the end of the row.
                let pap = find(papx, fc);
                cell.push_str(&para.text);
                para = RichText::default();
                if pap.ttp {
                    rows.push(std::mem::take(&mut row));
                    cell.clear();
                } else {
                    row.push(std::mem::take(&mut cell).trim_end_matches('\n').to_string());
                }
            }
            '\u{0b}' => para.push("\n", Marks::default()),
            '\u{01}' | '\u{08}' | '\u{05}' | '\u{02}' | '\u{1f}' => {}
            '\u{1e}' => para.push("-", Marks::default()),
            '\u{a0}' => para.push("\u{a0}", Marks::default()),
            c if chp.vanish => {
                let _ = c;
            }
            c => {
                let m = Marks { bold: chp.bold, italic: chp.italic, underline: chp.underline, strike: chp.strike, size: (chp.hps > 0 && chp.hps != 21 && chp.hps != 24).then(|| chp.hps as f32 / 2.), ..Default::default() };
                let mut buf = [0u8; 4];
                para.push(c.encode_utf8(&mut buf), m);
            }
        }
    }
    flush_table(&mut rows, &mut blocks);
    if !para.text.is_empty() {
        blocks.push(Block::new(BlockKind::Text, para));
    }
    // Word ends the body with an empty paragraph; drop trailing empties.
    while blocks.len() > 1 && blocks.last().is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.text.text.trim().is_empty()) {
        blocks.pop();
    }
    if blocks.is_empty() {
        blocks.push(Block::text(""));
    }
    Document { blocks, ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_string() + name).unwrap()
    }

    #[test]
    fn reads_a_word97_document() {
        let d = import(&fixture("legacy.doc")).unwrap();
        let texts: Vec<String> = d.blocks.iter().map(|b| b.text.text.clone()).collect();
        assert!(texts.iter().any(|t| t == "年度报告"), "{texts:?}");
        let body = d.blocks.iter().find(|b| b.text.text.contains("加粗")).expect("body paragraph");
        assert!(body.text.spans().any(|(r, m)| m.bold && body.text.text[r].contains("加粗")));
        assert!(body.text.spans().any(|(r, m)| m.italic && body.text.text[r].contains("italic")));
        let table = d.blocks.iter().find_map(|b| if let BlockKind::Table(t) = &b.kind { Some(t) } else { None }).expect("table");
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1][1].blocks[0].text.text, "二乙");
    }

    #[test]
    fn rejects_other_files() {
        assert!(import(b"plain text").is_err());
    }
}
