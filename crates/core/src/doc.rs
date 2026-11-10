//! Word 97–2003 binary documents (.doc, and WPS's .wps which shares the
//! format), read per [MS-DOC]: the text through the piece table, character
//! formatting from the CHPX FKPs (bold, italic, underline, strike, size),
//! paragraph style and justification from the PAPX FKPs (headings by the
//! built-in heading styles), tables from cell and row marks, and field
//! results without their codes. Inline pictures come from the Data stream
//! PICF records (task-40), footnotes from the footnote story, list
//! membership from sprmPIlfo/sprmPIlvl + the PlfLst definitions.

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
    /// sprmCPicLocation on a U+0001 picture char: offset into the Data
    /// stream of its PICFAndOfficeArtData (task-40).
    pic: Option<u32>,
    /// task-40: revision marks (sprmCFRMarkDel / sprmCFRMarkIns).
    del: bool,
    ins: bool,
}

#[derive(Clone, Copy, Default)]
struct Pap {
    istd: u16,
    jc: u8,
    in_table: bool,
    ttp: bool,
    /// sprmPIlfo: 1-based index into PlfLfo (task-40: list membership).
    ilfo: u16,
    /// sprmPIlvl: level 0–8.
    ilvl: u8,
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
        0x6A03 => c.pic = u32_at(v, 0),
        0x0800 => c.del = toggle(v),
        0x0801 => c.ins = toggle(v),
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

#[derive(Default)]
pub struct ImportOptions<'a> {
    /// Library root: extracted pictures are written under `assets/` and the
    /// Image block's `src` is that relative path; without it pictures are
    /// still surfaced but carry `src = ""`.
    pub library_root: Option<&'a std::path::Path>,
}

pub fn import(bytes: &[u8]) -> Result<Document, Error> {
    import_opts(bytes, &ImportOptions::default())
}

/// One extracted picture: payload bytes + suggested extension.
struct Pic {
    bytes: Vec<u8>,
    ext: &'static str,
    /// Display size in px (PICMID dxa/dyaGoal at 96dpi).
    w: f32,
    h: f32,
}

pub fn import_opts(bytes: &[u8], opts: &ImportOptions) -> Result<Document, Error> {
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
    let data = cfb.stream("Data").unwrap_or_default();
    // FIB: FibBase (32) | csw | fibRgW | cslw | fibRgLw | cbRgFcLcb | fibRgFcLcb.
    let csw = u16_at(&word, 32).ok_or(Error::Corrupt("fib"))? as usize;
    let lw = 34 + csw * 2;
    let cslw = u16_at(&word, lw).ok_or(Error::Corrupt("fib"))? as usize;
    let ccp_text = u32_at(&word, lw + 2 + 3 * 4).ok_or(Error::Corrupt("fib"))?;
    let ccp_ftn = u32_at(&word, lw + 2 + 4 * 4).unwrap_or(0);
    let fclcb = lw + 2 + cslw * 4 + 2;
    let pair = |i: usize| (u32_at(&word, fclcb + i * 8).unwrap_or(0), u32_at(&word, fclcb + i * 8 + 4).unwrap_or(0));
    let (fc_clx, lcb_clx) = pair(33);
    let (fc_chpx, lcb_chpx) = pair(12);
    let (fc_papx, lcb_papx) = pair(13);
    let (fc_lst, lcb_lst) = pair(73);
    let (fc_lfo, lcb_lfo) = pair(74);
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
            0x460B => p.ilfo = u16_at(v, 0).unwrap_or(0),
            0x260A => p.ilvl = v.first().copied().unwrap_or(0),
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
    // Story chars for the footnote and annotation subdocuments (they
    // follow the main text in cp space — see story_chars).
    let ccp_hdd = u32_at(&word, lw + 2 + 5 * 4).unwrap_or(0);
    let ccp_atn = u32_at(&word, lw + 2 + 7 * 4).unwrap_or(0);
    let ftn_chars = story_chars(&word, plc, n, ccp_text, ccp_ftn);
    // Annotations sit after headers: ccpText + ccpFtn + ccpHdd.
    let atn_chars = story_chars(&word, plc, n, ccp_text + ccp_ftn + ccp_hdd, ccp_atn);
    // task-40: picture FCs → extracted payloads, assets written up-front so
    // assemble can drop Image blocks at their anchors.
    let mut pics: std::collections::HashMap<u32, (String, f32, f32)> = std::collections::HashMap::new();
    for (_, _, c) in &chpx {
        if let Some(fc) = c.pic
            && !pics.contains_key(&fc)
            && let Some(p) = pic_at(&data, fc)
        {
            let src = match opts.library_root {
                Some(root) => {
                    let name = format!("{}-doc-image{}{}", &uuid::Uuid::new_v4().simple().to_string()[..8], pics.len() + 1, p.ext);
                    let path = root.join("assets").join(&name);
                    if std::fs::create_dir_all(path.parent().unwrap_or(root)).is_ok() && std::fs::write(&path, &p.bytes).is_ok() {
                        format!("assets/{name}")
                    } else {
                        String::new()
                    }
                }
                None => String::new(),
            };
            pics.insert(fc, (src, p.w, p.h));
        }
    }
    let lists = list_kinds(&table, fc_lst, lcb_lst, fc_lfo, lcb_lfo);
    Ok(assemble(&chars, &chpx, &papx, &pics, &lists, &ftn_chars, &atn_chars))
}

/// Decode the chars of one subdocument story (cp range `cp0..cp0+len`)
/// from the piece table — footnote and annotation stories (task-40).
fn story_chars(word: &[u8], plc: &[u8], n: usize, cp0: u32, len: u32) -> Vec<char> {
    let mut out = vec![];
    if len == 0 {
        return out;
    }
    for k in 0..n {
        let (Some(a), Some(b)) = (u32_at(plc, k * 4), u32_at(plc, (k + 1) * 4)) else { break };
        if b <= cp0 {
            continue;
        }
        if a >= cp0 + len {
            break;
        }
        let pcd = (n + 1) * 4 + k * 8;
        let fcv = u32_at(plc, pcd + 2).unwrap_or(0);
        let compressed = fcv & 0x4000_0000 != 0;
        let mut fc = (fcv & 0x3FFF_FFFF) as usize;
        let mut count = (b - a) as usize;
        if a < cp0 {
            let skip = (cp0 - a) as usize;
            fc += if compressed { skip } else { skip * 2 };
            count -= skip;
        }
        let count = count.min((cp0 + len - a.max(cp0)) as usize);
        if compressed {
            for j in 0..count {
                let Some(&x) = word.get(fc / 2 + j) else { break };
                out.push(compressed_char(x));
            }
        } else {
            for j in 0..count {
                let Some(u) = u16_at(word, fc + j * 2) else { break };
                out.push(char::decode_utf16(std::iter::once(u)).next().unwrap().unwrap_or('\u{fffd}'));
            }
        }
    }
    out
}

/// task-40: PICF at `fc` in the Data stream → payload + display size.
/// PICF: lcb(4) cbHeader(2=0x44) mfpf.mm(2) then picmid.dxaGoal/dyaGoal at
/// fixed offsets inside the 68-byte header; the picture payload follows —
/// an OfficeArtInlineSpContainer for mm==MM_SHAPE. We scan the payload for
/// a blip signature rather than walking Escher records.
fn pic_at(data: &[u8], fc: u32) -> Option<Pic> {
    let p = data.get(fc as usize..)?;
    let lcb = u32_at(p, 0)? as usize;
    if p.len() < 0x48 || u16_at(p, 4) != Some(0x44) {
        return None;
    }
    let w_tw = u16_at(p, 0x1E).unwrap_or(0);
    let h_tw = u16_at(p, 0x20).unwrap_or(0);
    let mm = u16_at(p, 6).unwrap_or(0);
    let mut body = p.get(0x44..p.len().min(lcb.max(0x44)))?;
    if mm == 0x66 && !body.is_empty() {
        // MM_SHAPEFILE: a cchPicName byte + path precede the picture.
        let n = body[0] as usize;
        body = body.get(n + 1..).unwrap_or(&[]);
    }
    // Blip records (standalone 0xF007 / 0xF018..0xF117 or an FBSE header):
    // find the first embedded image signature anywhere in the payload.
    let (off, ext) = sniff_blip(body)?;
    Some(Pic {
        bytes: body[off..].to_vec(),
        ext,
        w: w_tw as f32 / 15.,
        h: h_tw as f32 / 15.,
    })
}

/// First compressed-image signature in a payload: 8-byte PNG, JPEG SOI,
/// WMF placeable header, EMF header. Skips Escher/UID prefixes.
fn sniff_blip(b: &[u8]) -> Option<(usize, &'static str)> {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    const JPEG: &[u8] = b"\xff\xd8\xff";
    const WMF: &[u8] = b"\xd7\xcd\xc6\x9a";
    const EMF: &[u8] = b"\x01\x00\x00\x00"; // EMR_HEADER type, followed by ENHMETA_SIGNATURE later — loose.
    let ext_of = |sig: &[u8]| match sig {
        PNG => ".png",
        JPEG => ".jpg",
        WMF => ".wmf",
        _ => ".emf",
    };
    for i in 0..b.len().saturating_sub(8) {
        for sig in [PNG, JPEG, WMF] {
            if b[i..].starts_with(sig) {
                return Some((i, ext_of(sig)));
            }
        }
    }
    // EMF: header type 1 + " EMF" signature at offset 0x28; give it a
    // bounded look.
    if b.starts_with(EMF) && b.get(0x28..0x2C) == Some(b" EMF") {
        return Some((0, ".emf"));
    }
    None
}

/// task-40: ilfo (1-based PlfLfo index) → bullet? Walks the LFO lsid →
/// LST → level-0 LVL's nfc (0x17 = bullet). Unknown/malformed → ordered.
fn list_kinds(table: &[u8], fc_lst: u32, lcb_lst: u32, fc_lfo: u32, lcb_lfo: u32) -> std::collections::HashMap<u16, bool> {
    let mut out = std::collections::HashMap::new();
    let (Some(lst), Some(lfo)) = (table.get(fc_lst as usize..(fc_lst + lcb_lst) as usize), table.get(fc_lfo as usize..(fc_lfo + lcb_lfo) as usize)) else { return out };
    let c_lfo = u32_at(lfo, 0).unwrap_or(0) as usize;
    // Each LFO: lsid(4) + 12 → level-0 LST nfc via its lsid.
    for i in 0..c_lfo.min((lfo.len() - 4) / 16) {
        let lsid = u32_at(lfo, 4 + i * 16).unwrap_or(0);
        if let Some(bullet) = lst_nfc(lst, lsid) {
            out.insert((i + 1) as u16, bullet);
        }
    }
    out
}

/// An LST with `lsid` → its level-0 LVL nfc is a bullet (0x17)?
fn lst_nfc(lst: &[u8], lsid: u32) -> Option<bool> {
    let c_lst = u16_at(lst, 0)? as usize;
    let mut o = 2usize;
    for _ in 0..c_lst {
        let body = lst.get(o..o + 28)?;
        if u32_at(body, 0)? == lsid {
            // LVLs of this LST follow after ALL LST headers; locate them
            // below. Level-0 is what our flat model needs.
            let simple = body[26] & 1 == 1;
            let n = if simple { 1 } else { 9 };
            return lvl_bullet(lst, o, c_lst, n);
        }
        // LST size = LSTF 28 + LVL array; advance past all LVL records.
        let simple = body[26] & 1 == 1;
        o += 28;
        for _ in 0..if simple { 1 } else { 9 } {
            let (cb1, cb2) = (*lst.get(o)? as usize, *lst.get(o + 1)? as usize);
            // XstSz counts its own 2 bytes too.
            let xst = u16_at(lst, o + 2 + 28 + cb1 + cb2).unwrap_or(2) as usize;
            o += 2 + 28 + cb1 + cb2 + xst;
        }
    }
    None
}

/// nfc of level `ilvl`'s LVL inside the LST starting at `lst[o]` — bullet?
fn lvl_bullet(lst: &[u8], o: usize, _c_lst: usize, _n: usize) -> Option<bool> {
    // o points at this LST's LSTF; its LVLs start at o+28 (per the
    // interleaved layout Word writes: LSTF then its LVLs, then next LSTF).
    // Take level 0's nfc.
    let lvl = lst.get(o + 30..o + 58)?;
    Some(lvl[4] != 0x17)
}

/// task-40: footnote story chars → note bodies, in order. Word writes
/// separator / continuationSeparator / continuationNotice paragraphs first
/// (each just 0x02 + mark); real notes follow, also 0x02-led.
fn footnote_bodies(chars: &[char]) -> Vec<String> {
    let mut paras: Vec<String> = vec![];
    let mut cur = String::new();
    for &c in chars {
        match c {
            '\r' | '\u{07}' => {
                paras.push(std::mem::take(&mut cur));
            }
            '\u{02}' | '\u{13}' | '\u{14}' | '\u{15}' => {}
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        paras.push(cur);
    }
    // Word emits exactly 3 leading separator paragraphs; extra refs guard
    // files without them.
    let mut bodies = paras;
    let drop = 3.min(bodies.len());
    bodies.drain(0..drop);
    bodies
}

/// task-40: annotation story → comment bodies, in order. Each paragraph
/// is `0x02 0x05` + text (the 0x02 is the comment-reference symbol, 0x05
/// the object ref); we take the text only.
fn comment_bodies(chars: &[char]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    for &c in chars {
        match c {
            '\r' | '\u{07}' => {
                let body: String = cur.chars().skip_while(|&c| c == '\u{02}' || c == '\u{05}').collect();
                out.push(body);
                cur.clear();
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur.chars().skip_while(|&c| c == '\u{02}' || c == '\u{05}').collect());
    }
    out.into_iter().filter(|s| !s.is_empty()).collect()
}

fn assemble(chars: &[(char, u32)], chpx: &[(u32, u32, Chp)], papx: &[(u32, u32, Pap)], pics: &std::collections::HashMap<u32, (String, f32, f32)>, lists: &std::collections::HashMap<u16, bool>, ftn_chars: &[char], atn_chars: &[char]) -> Document {
    let mut blocks: Vec<Block> = vec![];
    let mut para = RichText::default();
    // Field nesting: true while inside codes (between 0x13 and 0x14).
    let mut fields: Vec<bool> = vec![];
    let mut cell = String::new();
    let mut row: Vec<String> = vec![];
    let mut rows: Vec<Vec<String>> = vec![];
    let mut notes = footnote_bodies(ftn_chars).into_iter();
    let mut comments = comment_bodies(atn_chars).into_iter();
    // task-40 批注: (index into doc.comments, para offset where it opened).
    let mut open_comment: Option<(usize, usize, bool)> = None;
    let mut comment_count = 0usize;
    let mut comments_list: Vec<Comment> = vec![];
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
        let flush_para = |para: &mut RichText, blocks: &mut Vec<Block>| {
            if !para.text.is_empty() {
                blocks.push(Block::new(BlockKind::Text, std::mem::take(para)));
            }
        };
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
                // An open 批注 range crosses the mark: tag the tail and
                // continue on the next paragraph.
                if let Some((idx, start, _)) = &mut open_comment {
                    let id = comments_list.get(*idx).map(|c| c.id.clone()).unwrap_or_default();
                    para.update_marks(*start..para.len().max(*start), |m| m.comment = Some(id.clone()));
                    *start = 0;
                }
                let text = std::mem::take(&mut para);
                // task-40: an ilfo-backed paragraph is a list item; nfc 0x17
                // (bullet) else ordered. Everything else keeps the old
                // heading/text split.
                let kind = if pap.ilfo > 0 && pap.ilfo != 2047 {
                    match lists.get(&pap.ilfo) {
                        Some(false) => BlockKind::Bullet,
                        _ => BlockKind::Ordered { seq: None },
                    }
                } else if (1..=9).contains(&pap.istd) {
                    BlockKind::Heading { level: pap.istd.min(6) as u8, seq_auto: false }
                } else {
                    BlockKind::Text
                };
                let mut b = Block::new(kind, text);
                b.align = match pap.jc { 1 => Align::Center, 2 => Align::Right, 3 | 4 => Align::Justify, _ => Align::Left };
                blocks.push(b);
            }
            '\u{01}' => {
                if chp.pic.is_some() {
                    // Inline picture anchor (task-40): flush the run-in-
                    // progress and surface the extracted image as a block.
                    if let Some((src, w, h)) = chp.pic.and_then(|o| pics.get(&o)) {
                        flush_para(&mut para, &mut blocks);
                        blocks.push(Block::new(
                            BlockKind::Image { src_kind: "path".into(), src: src.clone(), width: (*w > 0.).then_some(*w), height: (*h > 0.).then_some(*h), caption: None, crop: None, wrap: None },
                            RichText::default(),
                        ));
                    }
                } else if open_comment.is_none() {
                    // 批注 range start (task-40): remember the para offset
                    // and this comment's index; its body is the next
                    // annotation paragraph.
                    let body = comments.next().unwrap_or_default();
                    comments_list.push(Comment::new(format!("c{comment_count}"), "", "", body));
                    open_comment = Some((comment_count, para.len(), true));
                    comment_count += 1;
                }
            }
            '\u{05}' => {
                // 批注 range end: mark everything since the open.
                if let Some((idx, start, _)) = open_comment.take() {
                    let id = comments_list.get(idx).map(|c| c.id.clone()).unwrap_or_default();
                    para.update_marks(start..para.len().max(start), |m| m.comment = Some(id.clone()));
                }
            }
            '\u{02}' => {
                // Footnote reference: attach the next note body.
                if let Some(body) = notes.next() {
                    para.push("\u{fffc}", Marks {
                        vert: Some(Vert::Superscript),
                        inline: Some(Inline { kind: InlineKind::Note(NoteBody { end: false, body: RichText::plain(&body) }), xml: String::new() }),
                        ..Default::default()
                    });
                }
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
            '\u{08}' | '\u{1f}' => {}
            '\u{1e}' => para.push("-", Marks::default()),
            '\u{a0}' => para.push("\u{a0}", Marks::default()),
            c if chp.vanish => {
                let _ = c;
            }
            c => {
                // task-40: revision marks → tracked runs (deleted text
                // keeps strike so it still reads as removed).
                let tracked = if chp.del {
                    Some(Tracked { kind: TrackKind::Del, id: String::new(), author: String::new(), date: String::new() })
                } else {
                    chp.ins.then(|| Tracked { kind: TrackKind::Ins, id: String::new(), author: String::new(), date: String::new() })
                };
                let m = Marks { bold: chp.bold, italic: chp.italic, underline: chp.underline, strike: chp.strike || chp.del, size: (chp.hps > 0 && chp.hps != 21 && chp.hps != 24).then(|| chp.hps as f32 / 2.), tracked, ..Default::default() };
                let mut buf = [0u8; 4];
                para.push(c.encode_utf8(&mut buf), m);
            }
        }
    }
    flush_table(&mut rows, &mut blocks);
    // An unterminated 批注 range: tag the tail anyway.
    if let Some((idx, start, _)) = open_comment.take() {
        let id = comments_list.get(idx).map(|c| c.id.clone()).unwrap_or_default();
        para.update_marks(start..para.len().max(start), |m| m.comment = Some(id.clone()));
    }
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
    Document { blocks, comments: comments_list, ..Default::default() }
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
