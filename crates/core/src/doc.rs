//! Word 97–2003 binary documents (.doc, and WPS's .wps which shares the
//! format), read per [MS-DOC]: the text through the piece table, character
//! formatting from the CHPX FKPs (bold, italic, underline, strike, size),
//! paragraph style and justification from the PAPX FKPs (headings by the
//! built-in heading styles), tables from cell and row marks, and field
//! results without their codes. Inline pictures come from the Data stream
//! PICF records (task-40), footnotes/endnotes through their reference PLCs, list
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
    /// sprmPOutLvl: 1–9, 0 for body text.
    outline: u8,
    in_table: bool,
    /// sprmPItap: how many tables it is in.
    itap: u32,
    ttp: bool,
    /// The end of a cell and of a row in a table that is in another.
    inner_cell: bool,
    inner_ttp: bool,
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
    let pair_count=u16_at(&word,fclcb-2).ok_or(Error::Corrupt("fib"))? as usize;
    let pair = |i: usize| if i>=pair_count {(0,0)} else {(u32_at(&word, fclcb + i * 8).unwrap_or(0), u32_at(&word, fclcb + i * 8 + 4).unwrap_or(0))};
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
            0x2640 => p.outline = v.first().map_or(0, |v| (v + 1) % 10),
            0x2416 => p.in_table = toggle(v),
            0x2417 => p.ttp = toggle(v),
            0x6649 => p.itap = u32_at(v, 0).unwrap_or(0),
            0x244B => p.inner_cell = toggle(v),
            0x244C => p.inner_ttp = toggle(v),
            0x460B => p.ilfo = u16_at(v, 0).unwrap_or(0),
            0x260A => p.ilvl = v.first().copied().unwrap_or(0),
            _ => {}
        });
        p
    });
    // Keep UTF-16 CPs and FCs even across surrogate pairs and piece boundaries.
    let mut units=vec![];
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
        let count = cp1.checked_sub(cp0).ok_or(Error::Corrupt("piece order"))? as usize;
        if compressed {
            let start = (fc / 2) as usize;
            let data=word.get(start..start+count).ok_or(Error::Corrupt("text range"))?;
            for (j,&b) in data.iter().enumerate() {
                units.push((compressed_char(b) as u16,(start+j) as u32,cp0+j as u32));
            }
        } else {
            let data=word.get(fc as usize..fc as usize+count*2).ok_or(Error::Corrupt("text range"))?;
            for (j,b) in data.as_chunks::<2>().0.iter().enumerate() {
                units.push((u16::from_le_bytes([b[0],b[1]]),fc+j as u32*2,cp0+j as u32));
            }
        }
    }
    let mut at=0;
    let chars:Vec<(char,u32,u32)>=char::decode_utf16(units.iter().map(|u|u.0)).map(|c| {
        let c=c.unwrap_or('\u{fffd}');let (_,fc,cp)=units[at];at+=c.len_utf16();(c,fc,cp)
    }).collect();
    drop(units);
    // Story chars for the footnote and annotation subdocuments (they
    // follow the main text in CP space — see story_units).
    let ccp_hdd = u32_at(&word, lw + 2 + 5 * 4).unwrap_or(0);
    let ccp_atn = u32_at(&word, lw + 2 + 7 * 4).unwrap_or(0);
    let ccp_edn=u32_at(&word,lw+2+8*4).unwrap_or(0);
    let atn_base=ccp_text.checked_add(ccp_ftn).and_then(|x|x.checked_add(ccp_hdd)).ok_or(Error::Corrupt("stories"))?;
    let edn_base=atn_base.checked_add(ccp_atn).ok_or(Error::Corrupt("stories"))?;
    let ftn=story_units(&word,plc,n,ccp_text,ccp_ftn);
    let edn=story_units(&word,plc,n,edn_base,ccp_edn);
    if ftn.len()!=ccp_ftn as usize||edn.len()!=ccp_edn as usize {return Err(Error::Corrupt("note story"));}
    let mut notes=std::collections::HashMap::new();
    read_notes(&table,pair(2),pair(3),&ftn,ccp_text,false,&mut notes)?;
    read_notes(&table,pair(46),pair(47),&edn,edn_base,true,&mut notes)?;
    if chars.iter().filter(|c|notes.contains_key(&c.2)).count()!=notes.len() {return Err(Error::Corrupt("note reference"));}
    // Annotations sit after headers: ccpText + ccpFtn + ccpHdd.
    let atn_units=story_units(&word,plc,n,atn_base,ccp_atn);
    if atn_units.len()!=ccp_atn as usize {return Err(Error::Corrupt("annotation story"));}
    let annotations=crate::doc_comments::read(&table,pair,&atn_units,atn_base,ccp_text,&chars)?;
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
    let lists = lists(&table, pair(73), pair(74));
    Ok(assemble(&chars, &chpx, &papx, &pics, &lists, &notes, &annotations))
}

/// Decode the chars of one subdocument story (cp range `cp0..cp0+len`)
/// from the piece table — footnote and annotation stories (task-40).
fn story_units(word: &[u8], plc: &[u8], n: usize, cp0: u32, len: u32) -> Vec<u16> {
    let mut out = vec![];
    let Some(end)=cp0.checked_add(len) else {return out;};
    if len == 0 {
        return out;
    }
    for k in 0..n {
        let (Some(a), Some(b)) = (u32_at(plc, k * 4), u32_at(plc, (k + 1) * 4)) else { break };
        if b <= cp0 {
            continue;
        }
        if a >= end {
            break;
        }
        let pcd = (n + 1) * 4 + k * 8;
        let fcv = u32_at(plc, pcd + 2).unwrap_or(0);
        let compressed = fcv & 0x4000_0000 != 0;
        let fc=(fcv&0x3FFF_FFFF) as usize/if compressed {2} else {1};
        let skip=cp0.saturating_sub(a) as usize;
        let Some(count)=b.min(end).checked_sub(a.max(cp0)) else {break;};
        if compressed {
            for j in 0..count as usize {
                let Some(&x) = word.get(fc+skip+j) else { break };
                out.push(compressed_char(x) as u16);
            }
        } else {
            for j in 0..count as usize {
                let Some(u) = u16_at(word,fc+(skip+j)*2) else { break };
                out.push(u);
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

/// What an ilfo (1-based PlfLfo index) stands for.
#[derive(Clone, Default)]
struct List {
    /// The list whose numbers it counts on.
    lsid: u32,
    /// The levels that are bullets, the numbers the others begin with, and those
    /// it begins again with where it comes in.
    bullets: [bool; 9],
    starts: [Option<u32>; 9],
    restarts: [Option<u32>; 9],
}

/// The lists by ilfo. Unknown/malformed ones are missing.
fn lists(table: &[u8], (fc_lst, lcb_lst): (u32, u32), (fc_lfo, lcb_lfo): (u32, u32)) -> std::collections::HashMap<u16, List> {
    let mut out = std::collections::HashMap::new();
    let (Some(lst), Some(lfo)) = (table.get(fc_lst as usize..), table.get(fc_lfo as usize..)) else { return out };
    if lcb_lst == 0 || lcb_lfo == 0 { return out }
    let n = u16_at(lst, 0).unwrap_or(0) as usize;
    if n == 2 && lcb_lst == 134 {
        // What PureOffice wrote before, with the levels at other places: bullets and one numbered list.
        out.insert(1, List { bullets: [true; 9], ..Default::default() });
        return out;
    }
    // The LVLs of all lists follow their LSTFs.
    let mut o = 2 + n * 28;
    let mut found = std::collections::HashMap::new();
    for i in 0..n {
        let Some(head) = lst.get(2 + i * 28..30 + i * 28) else { break };
        let mut list = List { lsid: u32_at(head, 0).unwrap_or(0), ..Default::default() };
        for level in 0..if head[26] & 1 == 1 { 1 } else { 9 } {
            let Some((start, bullet, len)) = lst.get(o..).and_then(level_of) else { break };
            (list.starts[level], list.bullets[level]) = (Some(start), bullet);
            o += len;
        }
        found.insert(list.lsid, list);
    }
    let n = (u32_at(lfo, 0).unwrap_or(0) as usize).min(0x7FE);
    // An LFOData for each after all LFOs, with the levels it changes.
    let mut o = 4 + n * 16;
    for i in 0..n {
        let Some(head) = lfo.get(4 + i * 16..20 + i * 16) else { break };
        let mut list = u32_at(head, 0).and_then(|id| found.get(&id)).cloned();
        o += 4;
        for _ in 0..head[12] {
            let (Some(start), Some(flags)) = (u32_at(lfo, o), u32_at(lfo, o + 4)) else { break };
            o += 8;
            let level = (flags as usize & 15).min(8);
            let own = if flags & 0x20 != 0 { lfo.get(o..).and_then(level_of) } else { None };
            if let Some((_, _, len)) = own { o += len; }
            let Some(list) = &mut list else { continue };
            if let Some((_, bullet, _)) = own { list.bullets[level] = bullet; }
            if flags & 0x10 != 0 { list.restarts[level] = Some(own.map_or(start, |l| l.0)); }
        }
        if let Some(list) = list { out.insert((i + 1) as u16, list); }
    }
    out
}

/// An LVL's first number, whether it is a bullet (or nothing), and its length.
fn level_of(b: &[u8]) -> Option<(u32, bool, usize)> {
    let head = b.get(..28)?;
    let text = 28 + head[24] as usize + head[25] as usize;
    Some((u32_at(head, 0)?, matches!(head[4], 0x17 | 0xFF), text + 2 + u16_at(b, text)? as usize * 2))
}

/// The lists as they count: each level from its start again after an item of one above it.
#[derive(Default)]
struct Counts { levels: std::collections::HashMap<u32, [Option<u32>; 9]>, used: std::collections::HashSet<u16> }

impl Counts {
    fn next(&mut self, ilfo: u16, list: &List, level: usize) -> u32 {
        let counts = self.levels.entry(list.lsid).or_default();
        if self.used.insert(ilfo) {
            for (n, _) in counts.iter_mut().zip(list.restarts).filter(|(_, r)| r.is_some()) { *n = None; }
        }
        let number = counts[level].map_or(list.restarts[level].or(list.starts[level]).unwrap_or(1), |n| n.saturating_add(1));
        counts[level] = Some(number);
        counts[level + 1..].fill(None);
        number
    }
}

/// The numbers of items by ilfo and level.
#[cfg(test)]
pub(crate) fn list_numbers(table: &[u8], lst: (u32, u32), lfo: (u32, u32), items: &[(u16, usize)]) -> Vec<u32> {
    let (lists, mut counts) = (lists(table, lst, lfo), Counts::default());
    items.iter().map(|(id, level)| counts.next(*id, &lists[id], *level)).collect()
}

fn read_notes(table: &[u8], refs: (u32,u32), txt: (u32,u32), story: &[u16], base: u32, end: bool, notes: &mut std::collections::HashMap<u32,NoteBody>) -> Result<(),Error> {
    if story.is_empty()&&refs.1==0&&txt.1==0 {return Ok(());}
    let part=|(fc,len):(u32,u32)|if len==0 {Ok(&[][..])} else {table.get(fc as usize..).and_then(|b|b.get(..len as usize)).ok_or(Error::Corrupt("note table"))};
    let refs=part(refs)?;let txt=part(txt)?;
    if !refs.is_empty()&&(refs.len()<4||!(refs.len()-4).is_multiple_of(6)) {return Err(Error::Corrupt("note references"));}
    let n=refs.len().saturating_sub(4)/6;
    if story.is_empty()&&n==0&&txt.is_empty() {return Ok(());}
    // Older PureOffice used absolute CPs plus three separator rows in a Plc16.
    let legacy=!end&&n>0&&txt.len()==(n+3)*6+4&&u32_at(txt,0)==Some(base)
        &&story.starts_with(&[2,13,2,13,2,13])
        &&u32_at(txt,(n+3)*4)==base.checked_add(story.len() as u32)
        &&(0..n+3).all(|i|u16_at(txt,(n+4)*4+i*2)==Some(i as u16))
        &&(0..n).all(|i|u16_at(refs,(n+1)*4+i*2)==Some((i+3) as u16));
    if !legacy&&(txt.len()!=(n+2)*4||u32_at(txt,n*4).map(|p|p as usize+1)!=Some(story.len())) {return Err(Error::Corrupt("note text positions"));}
    let mut previous=None;
    for i in 0..n {
        let cp=u32_at(refs,i*4).ok_or(Error::Corrupt("note reference"))?;
        if previous.is_some_and(|p|cp<=p) {return Err(Error::Corrupt("note reference order"));}
        previous=Some(cp);
        let k=if legacy {i+3} else {i};let origin=if legacy {base} else {0};
        let a=u32_at(txt,k*4).and_then(|p|p.checked_sub(origin)).ok_or(Error::Corrupt("note start"))? as usize;
        let b=u32_at(txt,(k+1)*4).and_then(|p|p.checked_sub(origin)).ok_or(Error::Corrupt("note end"))? as usize;
        let range=story.get(a..b).filter(|s|s.last()==Some(&13)).ok_or(Error::Corrupt("note range"))?;
        let range=&range[..range.len()-1];let range=range.strip_prefix(&[2]).unwrap_or(range);
        let mut fields=vec![];let mut body=String::new();
        for c in char::decode_utf16(range.iter().copied()).map(|c|c.unwrap_or('\u{fffd}')) {
            match c {
                '\u{13}'=>fields.push(true),
                '\u{14}'=>if let Some(f)=fields.last_mut() {*f=false;},
                '\u{15}'=>{fields.pop();}
                _ if fields.iter().any(|f|*f)=>{}
                '\r'|'\u{0b}'|'\u{07}'=>body.push('\n'),
                c=>body.push(c),
            }
        }
        if notes.insert(cp,NoteBody {end,body:RichText::plain(body)}).is_some() {return Err(Error::Corrupt("duplicate note reference"));}
    }
    Ok(())
}

impl Pap {
    /// How many tables the paragraph is in.
    fn depth(&self) -> usize { if self.in_table { self.itap.clamp(1, 32) as usize } else { 0 } }
}

/// A table that is being read, up to the row and the cell it is at.
#[derive(Default)]
struct OpenTable { rows: Vec<Vec<Vec<Block>>>, row: Vec<Vec<Block>>, cell: Vec<Block> }

/// Where what is in `depth` tables goes: begins those there are not yet, and puts the ones that
/// are over into what is around them.
fn reach<'a>(tables: &'a mut Vec<OpenTable>, depth: usize, blocks: &'a mut Vec<Block>) -> &'a mut Vec<Block> {
    while tables.len() > depth {
        let Some(mut t) = tables.pop() else { break };
        if !t.cell.is_empty() { t.row.push(t.cell); }
        if !t.row.is_empty() { t.rows.push(t.row); }
        if !t.rows.is_empty() { tables.last_mut().map_or(&mut *blocks, |t| &mut t.cell).push(crate::legacy::cells_table_block(t.rows)); }
    }
    tables.resize_with(depth, OpenTable::default);
    tables.last_mut().map_or(blocks, |t| &mut t.cell)
}

/// Makes the paragraphs into blocks: the lists so far, and the list and number of each item.
struct Items<'a> { lists: &'a std::collections::HashMap<u16, List>, counts: Counts, of: std::collections::HashMap<BlockId, (u32, u32)> }

impl Items<'_> {
    fn add(&mut self, mut into: &mut Vec<Block>, pap: Pap, text: RichText) {
        // task-40: an ilfo-backed paragraph is a list item; nfc 0x17
        // (bullet) else ordered. Everything else keeps the old
        // heading/text split.
        let mut item = None;
        let kind = if pap.ilfo > 0 && pap.ilfo != 2047 {
            let level = (pap.ilvl as usize).min(8);
            let list = self.lists.get(&pap.ilfo).cloned().unwrap_or(List { lsid: u32::MAX - u32::from(pap.ilfo), ..Default::default() });
            into = crate::docx::import::sink(into, level, |b| self.of.get(&b.id).is_some_and(|i| i.0 == list.lsid));
            // Word counts a list on over what stands between its items.
            if list.bullets[level] { item = Some((list.lsid, 0)); BlockKind::Bullet } else {
                let n = self.counts.next(pap.ilfo, &list, level);
                let next = into.last().and_then(|b| self.of.get(&b.id)).map_or(1, |i| i.1.saturating_add(1));
                item = Some((list.lsid, n));
                BlockKind::Ordered { seq: (n != next).then_some(n) }
            }
        } else if let Some(level) = [pap.istd, u16::from(pap.outline)].into_iter().find(|l| (1..=9).contains(l)) {
            BlockKind::Heading { level: level.min(6) as u8, seq_auto: false }
        } else {
            BlockKind::Text
        };
        let mut b = Block::new(kind, text);
        b.align = match pap.jc { 1 => Align::Center, 2 => Align::Right, 3 | 4 => Align::Justify, _ => Align::Left };
        if let Some(i) = item { self.of.insert(b.id, i); }
        into.push(b);
    }
}

fn assemble(chars: &[(char, u32, u32)], chpx: &[(u32, u32, Chp)], papx: &[(u32, u32, Pap)], pics: &std::collections::HashMap<u32, (String, f32, f32)>, lists: &std::collections::HashMap<u16, List>, notes: &std::collections::HashMap<u32,NoteBody>, annotations: &crate::doc_comments::Annotations) -> Document {
    let mut blocks: Vec<Block> = vec![];
    let mut items = Items { lists, counts: Counts::default(), of: Default::default() };
    let mut para = RichText::default();
    // A picture came in this paragraph.
    let mut pictured = false;
    // The tables the text is in, the outermost first.
    let mut tables: Vec<OpenTable> = vec![];
    // Field nesting: true while inside codes (between 0x13 and 0x14).
    let mut fields: Vec<bool> = vec![];
    // task-40 批注: (index into doc.comments, para offset where it opened).
    let mut open_comment: Option<(usize, usize, bool)> = None;
    let mut comment_count = 0usize;
    let comments_list=annotations.comments.clone();
    let mut events:Vec<_>=annotations.ranges.iter().flat_map(|&(a,b,i)|[(a,true,i),(b,false,i)]).collect();events.sort_unstable();
    let mut next_event=0;let mut active=std::collections::BTreeSet::new();
    for &(ch,fc,cp) in chars {
        while let Some(&(at,start,i))=events.get(next_event) {
            if at>cp {break;}
            if start {active.insert(i);} else {active.remove(&i);}next_event+=1;
        }
        let comment=active.last().and_then(|&i|comments_list.get(i)).map(|c|c.id.clone());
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
        if let Some(note)=notes.get(&cp) {
            para.push("\u{fffc}",Marks {comment,vert:Some(Vert::Superscript),inline:Some(crate::docxml::to_inline(InlineKind::Note(note.clone()))),..Default::default()});
            continue;
        }
        let chp = find(chpx, fc);
        match ch {
            // A paragraph's end, of which some are a cell's or a row's.
            '\r' | '\u{0c}' | '\u{07}' => {
                let pap = find(papx, fc);
                let depth = pap.depth().max(usize::from(ch == '\u{07}'));
                let into = reach(&mut tables, depth, &mut blocks);
                // An open 批注 range crosses the mark: tag the tail and
                // continue on the next paragraph.
                if let Some((idx, start, _)) = &mut open_comment {
                    let id = comments_list.get(*idx).map(|c| c.id.clone()).unwrap_or_default();
                    para.update_marks(*start..para.len().max(*start), |m| m.comment = Some(id.clone()));
                    *start = 0;
                }
                let text = std::mem::take(&mut para);
                let inner = depth > 1 && ch == '\r';
                let (ends_row, ends_cell) = (if inner { pap.inner_ttp } else { ch == '\u{07}' && pap.ttp }, if inner { pap.inner_cell } else { ch == '\u{07}' });
                // The picture was the paragraph; and what has to stand after a table to end the cell is none.
                let nothing = text.is_empty() && (pictured || ends_cell && into.last().is_some_and(|b| matches!(b.kind, BlockKind::Table(_))));
                pictured = false;
                if !ends_row && !nothing { items.add(into, pap, text); }
                let Some(table) = tables.last_mut() else { continue };
                if ends_row {
                    table.cell.clear();
                    let row = std::mem::take(&mut table.row);
                    table.rows.push(row);
                } else if ends_cell {
                    let cell = std::mem::take(&mut table.cell);
                    table.row.push(cell);
                }
            }
            '\u{01}' => {
                if chp.pic.is_some() {
                    // Inline picture anchor (task-40): flush the run-in-
                    // progress and surface the extracted image as a block.
                    if let Some((src, w, h)) = chp.pic.and_then(|o| pics.get(&o)) {
                        let into = reach(&mut tables, find(papx, fc).depth(), &mut blocks);
                        if !para.text.is_empty() { into.push(Block::new(BlockKind::Text, std::mem::take(&mut para))); }
                        pictured = true;
                        into.push(Block::new(
                            BlockKind::Image { src_kind: "path".into(), src: src.clone(), width: (*w > 0.).then_some(*w), height: (*h > 0.).then_some(*h), caption: None, crop: None, wrap: None },
                            RichText::default(),
                        ));
                    }
                } else if annotations.legacy&&open_comment.is_none()&&comment_count<comments_list.len() {
                    // 批注 range start (task-40): remember the para offset
                    // and this comment's index; its body is the next
                    // annotation paragraph.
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
            '\u{02}'=>{}
            '\u{0b}' => para.push("\n", Marks {comment,..Default::default()}),
            '\u{08}' | '\u{1f}' => {}
            '\u{1e}' => para.push("-", Marks {comment,..Default::default()}),
            '\u{a0}' => para.push("\u{a0}", Marks {comment,..Default::default()}),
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
                let m = Marks {comment,bold: chp.bold, italic: chp.italic, underline: chp.underline, strike: chp.strike || chp.del, size: (chp.hps > 0 && chp.hps != 21 && chp.hps != 24).then(|| chp.hps as f32 / 2.), tracked, ..Default::default() };
                let mut buf = [0u8; 4];
                para.push(c.encode_utf8(&mut buf), m);
            }
        }
    }
    reach(&mut tables, 0, &mut blocks);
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

    #[test]
    fn old_notes_unicode_compatibility() {
        let doc=import(include_bytes!("../tests/fixtures/legacy-notes.doc")).unwrap();
        assert!(doc.blocks[0].text.text.starts_with("旧版😀 加粗"));
        assert!(doc.blocks[0].text.spans().any(|(r,m)|m.bold&&&doc.blocks[0].text.text[r]=="加粗"));
        let notes:Vec<_>=doc.blocks[0].text.spans().filter_map(|(_,m)|match &m.inline {
            Some(Inline {kind:InlineKind::Note(n),..})=>Some((n.end,n.body.text.as_str())),_=>None,
        }).collect();
        assert_eq!(notes,vec![(false,"脚注一😀\n第二行"),(false,"脚注二")]);
        let converted=import(&crate::doc_write::export(&doc)).unwrap();
        assert_eq!(converted.blocks[0].text,doc.blocks[0].text);
    }

    #[test]
    fn note_story_ranges_utf16_and_compressed() {
        let plc=|ends:&[u32],offsets:&[u32]| {
            let mut p:Vec<u8>=ends.iter().flat_map(|x|x.to_le_bytes()).collect();
            for &fc in offsets {p.extend_from_slice(&0u16.to_le_bytes());p.extend_from_slice(&fc.to_le_bytes());p.extend_from_slice(&0u16.to_le_bytes());}
            p
        };
        let word=b"PREFIXbody\r";
        let p=plc(&[0,word.len() as u32],&[0x4000_0000]);
        assert_eq!(story_units(word,&p,1,6,5),"body\r".encode_utf16().collect::<Vec<_>>());
        let word:Vec<u8>="前😀后".encode_utf16().flat_map(|u|u.to_le_bytes()).collect();
        let p=plc(&[0,2,4],&[0,4]);
        assert_eq!(String::from_utf16(&story_units(&word,&p,2,1,3)).unwrap(),"😀后");
    }

    #[test]
    fn malformed_note_table_is_rejected() {
        assert!(read_notes(&[0;4],(0,4),(u32::MAX,0),&[],0,false,&mut std::collections::HashMap::new()).is_ok());
        let refs=[0u32.to_le_bytes(),1u32.to_le_bytes()].concat();
        let mut table=[refs,1u16.to_le_bytes().to_vec()].concat();
        let txt=table.len() as u32;
        table.extend([0u32,3,4].iter().flat_map(|p|p.to_le_bytes()));
        let mut out=std::collections::HashMap::new();
        assert!(read_notes(&table,(0,10),(txt,12),&[2,65,13,13],0,false,&mut out).is_ok());
        assert_eq!(out[&0].body.text,"A");
        table[txt as usize..txt as usize+4].copy_from_slice(&4u32.to_le_bytes());
        assert!(read_notes(&table,(0,10),(txt,12),&[2,65,13,13],0,false,&mut std::collections::HashMap::new()).is_err());
    }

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
