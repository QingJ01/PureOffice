//! 另存为 Word 97–2003 (.doc). Starts from a minimal reference document
//! (`assets/base.doc`: stylesheet, font table, document properties and one
//! section) and writes the text, the piece table, character runs (bold,
//! italic, underline, strike, size) and paragraph properties (alignment,
//! outline level, table cells and rows) per [MS-DOC], updating the FIB
//! entries that point at them. Everything else that refers to character
//! positions in the reference is dropped.

use crate::model::*;
use std::io::Write;

const BASE: &[u8] = include_bytes!("../assets/base.doc");
/// FibRgFcLcb97 entries kept from the reference (not tied to its text).
const KEEP: &[usize] = &[0, 1, 15, 31];
const FND_REF: usize = 2;
const FND_TXT: usize = 3;
const AND_REF: usize = 4;
const AND_TXT: usize = 5;
const SED: usize = 6;
const BTE_CHPX: usize = 12;
const BTE_PAPX: usize = 13;
const CLX: usize = 33;
const PLF_LST: usize = 73;
const PLF_LFO: usize = 74;

#[derive(Clone, PartialEq, Default)]
struct Chp {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    hps: u16,
    /// sprmCFSpec: a special char (task-40: picture anchors, note refs).
    spec: bool,
    /// sprmCPicLocation on a picture char: its FC in the Data stream.
    pic: Option<u32>,
    /// task-40: revision marks (sprmCFRMarkDel / sprmCFRMarkIns).
    del: bool,
    ins: bool,
}

impl Chp {
    fn grpprl(&self) -> Vec<u8> {
        let mut g = vec![];
        for (on, sprm) in [(self.bold, 0x0835u16), (self.italic, 0x0836), (self.strike, 0x0837)] {
            if on {
                g.extend_from_slice(&sprm.to_le_bytes());
                g.push(1);
            }
        }
        if self.underline {
            g.extend_from_slice(&0x2A3Eu16.to_le_bytes());
            g.push(1);
        }
        if self.hps > 0 {
            g.extend_from_slice(&0x4A43u16.to_le_bytes());
            g.extend_from_slice(&self.hps.to_le_bytes());
        }
        for (on, sprm) in [(self.del, 0x0800u16), (self.ins, 0x0801)] {
            if on {
                g.extend_from_slice(&sprm.to_le_bytes());
                g.push(1);
            }
        }
        if self.spec {
            g.extend_from_slice(&0x0855u16.to_le_bytes());
            g.push(1);
        }
        if let Some(fc) = self.pic {
            g.extend_from_slice(&0x6A03u16.to_le_bytes());
            g.extend_from_slice(&fc.to_le_bytes());
        }
        g
    }
}

#[derive(Clone, PartialEq, Default)]
struct Pap {
    jc: u8,
    outline: Option<u8>,
    in_table: bool,
    /// Row end: carries the row's cell layout.
    row_end: Option<usize>,
    /// task-40: list membership — 1-based ilfo (1=bullet LFO, 2=ordered).
    ilfo: u16,
}

impl Pap {
    fn grpprl(&self) -> Vec<u8> {
        let mut g = vec![];
        if self.jc != 0 {
            g.extend_from_slice(&0x2403u16.to_le_bytes());
            g.push(self.jc);
        }
        if let Some(l) = self.outline {
            g.extend_from_slice(&0x2640u16.to_le_bytes());
            g.push(l);
        }
        if self.ilfo > 0 {
            g.extend_from_slice(&0x460Bu16.to_le_bytes());
            g.extend_from_slice(&self.ilfo.to_le_bytes());
            g.extend_from_slice(&0x260Au16.to_le_bytes());
            g.push(0);
        }
        if self.in_table {
            g.extend_from_slice(&0x2416u16.to_le_bytes());
            g.push(1);
        }
        if let Some(n) = self.row_end {
            g.extend_from_slice(&0x2417u16.to_le_bytes());
            g.push(1);
            // sprmTDefTable: itcMac, rgdxaCenter[itcMac+1], rgTc80[itcMac].
            let n = n.clamp(1, 63);
            let width = 9000 / n as i16;
            let mut op = vec![n as u8];
            for i in 0..=n {
                op.extend_from_slice(&(i as i16 * width).to_le_bytes());
            }
            for _ in 0..n {
                // TC80: flags (2), wWidth (2), four Brc80 borders (single, 0.5pt).
                op.extend_from_slice(&[0, 0, 0, 0]);
                for _ in 0..4 {
                    op.extend_from_slice(&[4, 1, 0, 0]);
                }
            }
            g.extend_from_slice(&0xD608u16.to_le_bytes());
            g.extend_from_slice(&(op.len() as u16 + 1).to_le_bytes());
            g.extend_from_slice(&op);
        }
        g
    }
}

/// The document as Word paragraphs: text (UTF-16), and per-character /
/// per-paragraph properties.
#[derive(Default)]
struct Flat {
    text: Vec<u16>,
    chp: Vec<Chp>,
    /// (index of the paragraph mark, props).
    paras: Vec<(usize, Pap)>,
    /// task-40: the Data stream (PICFAndOfficeArtData records) while flat.
    data: Vec<u8>,
    /// Library root for resolving Image `src`s.
    root: Option<std::path::PathBuf>,
    /// cp of each U+0002 footnote-reference char in the main story.
    fnd_refs: Vec<u32>,
    /// cp of each U+0005 annotation-reference char (comment close anchor).
    and_refs: Vec<u32>,
    /// Comment bodies in reference order.
    comments: Vec<String>,
    /// Comment ids already anchored (dedupe the runs of one comment).
    seen_comments: std::collections::HashSet<String>,
    /// id → comment body text, for resolving `Marks::comment`.
    comment_map: std::collections::HashMap<String, String>,
    /// Footnote bodies in reference order (the note's text).
    notes: Vec<String>,
}

impl Flat {
    fn push_u16(&mut self, u: u16, c: &Chp) {
        self.text.push(u);
        self.chp.push(c.clone());
    }

    fn push(&mut self, s: &str, c: &Chp) {
        for u in s.encode_utf16() {
            let u = match u {
                0xFFFC => continue,
                0x0A => 0x0B,
                u if u < 0x20 && u != 0x09 => 0x20,
                u => u,
            };
            self.push_u16(u, c);
        }
    }

    /// task-40: an embedded inline object — the raw char plus its chp
    /// (push() maps control codes away).
    fn raw(&mut self, ch: u16, c: &Chp) {
        self.push_u16(ch, c);
    }

    /// task-40: one image's PICFAndOfficeArtData into the Data stream → FC.
    fn data_pic(&mut self, bytes: &[u8], w_tw: u16, h_tw: u16) -> u32 {
        let fc = self.data.len() as u32;
        let sp = inline_sp_container(bytes);
        let mut picf = Vec::with_capacity(0x44);
        picf.extend_from_slice(&(0x44 + sp.len() as u32).to_le_bytes());
        picf.extend_from_slice(&0x44u16.to_le_bytes());
        picf.extend_from_slice(&0x0064u16.to_le_bytes()); // MFPF.mm = MM_SHAPE
        picf.extend_from_slice(&[0; 6]); // xExt/yExt/swHMF
        picf.extend_from_slice(&[0; 14]); // PICF_Shape
        picf.extend_from_slice(&w_tw.to_le_bytes());
        picf.extend_from_slice(&h_tw.to_le_bytes());
        picf.extend_from_slice(&1000u16.to_le_bytes()); // mx = my = 100%
        picf.extend_from_slice(&1000u16.to_le_bytes());
        picf.extend_from_slice(&[0; 10]); // reserved1/2 + fReserved/bpp
        for _ in 0..4 {
            picf.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]); // Brc80: none
        }
        picf.extend_from_slice(&[0; 6]); // reserved3 + cProps(2 at end)
        picf.extend_from_slice(&[0; 2]);
        self.data.extend_from_slice(&picf);
        self.data.extend_from_slice(&sp);
        fc
    }

    fn mark(&mut self, ch: u16, p: Pap) {
        self.text.push(ch);
        self.chp.push(Chp::default());
        self.paras.push((self.text.len() - 1, p));
    }

    fn rich(&mut self, t: &RichText, base: &Chp) {
        for (range, m) in t.spans() {
            let c = Chp { bold: base.bold || m.bold, italic: base.italic || m.italic, underline: m.underline, strike: m.strike, hps: m.size.map(|s| (s * 2.).round() as u16).unwrap_or(base.hps), del: m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del), ins: m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins), ..Default::default() };
            // A run may carry an inline object (task-40: footnotes): split
            // at U+FFFC and emit each object as its special char.
            let mut rest = &t.text[range];
            while let Some(i) = rest.find('\u{fffc}') {
                self.push(&rest[..i], &c);
                let note_body = match &m.inline {
                    Some(Inline { kind: InlineKind::Note(n), .. }) if !n.end => Some(n.body.text.clone()),
                    // docx import keeps unedited notes as raw w: markup;
                    // the text inside their w:t elements is close enough.
                    Some(Inline { kind: InlineKind::Other { tag }, xml, .. }) if tag == "footnote" => Some(crate::docx::import::xml_text(xml)),
                    _ => None,
                };
                if let Some(body) = note_body {
                    self.fnd_refs.push(self.text.len() as u32);
                    self.notes.push(body);
                    self.raw(0x02, &Chp { spec: true, ..c.clone() });
                }
                rest = &rest[i + 3..];
            }
            // task-40 批注: a comment's range is bracketed by U+0001…U+0005
            // special chars; the body goes to the annotation story. Only
            // the first run of an id anchors (dedupe consecutive runs).
            let is_comment = m.comment.as_ref().is_some_and(|id| self.comment_map.contains_key(id) && self.seen_comments.insert(id.clone()));
            if is_comment {
                self.raw(0x01, &Chp { spec: true, ..c.clone() });
            }
            self.push(rest, &c);
            if is_comment {
                let id = m.comment.clone().unwrap_or_default();
                self.and_refs.push(self.text.len() as u32);
                self.comments.push(self.comment_map.get(&id).cloned().unwrap_or_default());
                self.raw(0x05, &Chp { spec: true, ..c.clone() });
            }
        }
    }

    /// task-40: an Image block → U+0001 + PICF in the Data stream. Resolves
    /// `src` under the library root; missing/undecodable → plain paragraph.
    fn image(&mut self, src: &str, width: Option<f32>, height: Option<f32>, jc: u8) {
        let Some(root) = self.root.clone() else {
            self.mark(0x0D, Pap { jc, ..Default::default() });
            return;
        };
        let pic = crate::store::export_path_in(&root, src)
            .and_then(|p| crate::store::read_bounded(&p, crate::store::EXPORT_FILE_LIMIT).ok())
            .and_then(|bytes| normalize_pic(&bytes));
        let Some((bytes, (nw, nh))) = pic else {
            self.mark(0x0D, Pap { jc, ..Default::default() });
            return;
        };
        // Natural size in twips (96dpi); explicit w/h override, scaling the
        // other side by the natural ratio.
        let w_tw = (width.unwrap_or(nw as f32) * 15.) as u16;
        let h_tw = (height.unwrap_or(nh as f32) * 15.) as u16;
        let fc = self.data_pic(&bytes, w_tw.max(1), h_tw.max(1));
        self.raw(0x01, &Chp { spec: true, pic: Some(fc), ..Default::default() });
        self.mark(0x0D, Pap { jc, ..Default::default() });
    }

    fn blocks(&mut self, bs: &[Block]) {
        let mut seq = 0u32;
        for b in bs {
            let jc = match b.align { Align::Center => 1, Align::Right => 2, Align::Justify => 3, Align::Left => 0 };
            match &b.kind {
                BlockKind::Table(t) => {
                    for row in &t.rows {
                        for cell in row {
                            let text: Vec<String> = cell.blocks.iter().map(|b| b.text.text.clone()).collect();
                            self.push(&text.join("\n"), &Chp::default());
                            self.mark(0x07, Pap { in_table: true, ..Default::default() });
                        }
                        self.mark(0x07, Pap { in_table: true, row_end: Some(row.len()), ..Default::default() });
                    }
                    continue;
                }
                BlockKind::PageBreak => {
                    self.mark(0x0C, Pap::default());
                    continue;
                }
                BlockKind::Divider => {
                    self.mark(0x0D, Pap::default());
                    continue;
                }
                BlockKind::Image { src, width, height, .. } => {
                    self.image(src, *width, *height, jc);
                    continue;
                }
                _ => {}
            }
            let mut base = Chp::default();
            let mut pap = Pap { jc, ..Default::default() };
            match &b.kind {
                BlockKind::Heading { level, .. } => {
                    base.bold = true;
                    base.hps = [44, 32, 30, 28, 24, 24][(*level as usize).clamp(1, 6) - 1];
                    pap.outline = Some(level.saturating_sub(1));
                }
                // task-40: real list formatting (ilfo 1=bullet, 2=ordered)
                // instead of a literal bullet/number prefix.
                BlockKind::Bullet => pap.ilfo = 1,
                BlockKind::Ordered { seq: s } => {
                    seq = s.unwrap_or(seq + 1);
                    pap.ilfo = 2;
                }
                BlockKind::Todo { done } => self.push(if *done { "☑ " } else { "☐ " }, &base),
                _ => {}
            }
            if !matches!(b.kind, BlockKind::Ordered { .. }) {
                seq = 0;
            }
            match &b.kind {
                BlockKind::Code { .. } => {
                    for line in b.text.text.split('\n') {
                        self.push(line, &base);
                        self.mark(0x0D, pap.clone());
                    }
                }
                _ => {
                    self.rich(&b.text, &base);
                    self.mark(0x0D, pap);
                }
            }
            if !b.children.is_empty() {
                self.blocks(&b.children);
            }
        }
    }
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn put32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

/// task-40: non-PNG/JPEG payloads re-encoded to PNG so every image embeds
///; returns (compressed bytes, natural px size).
fn normalize_pic(bytes: &[u8]) -> Option<(Vec<u8>, (u32, u32))> {
    if let Some(px) = png_size(bytes) {
        return Some((bytes.to_vec(), px));
    }
    if let Some(px) = jpeg_size(bytes) {
        return Some((bytes.to_vec(), px));
    }
    let img = image::load_from_memory(bytes).ok()?;
    let px = (img.width(), img.height());
    let mut out = std::io::Cursor::new(vec![]);
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some((out.into_inner(), px))
}

/// IHDR size of a PNG.
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    (b.len() >= 24 && b.starts_with(b"\x89PNG\r\n\x1a\n")).then(|| (u32::from_be_bytes(b[16..20].try_into().unwrap()), u32::from_be_bytes(b[20..24].try_into().unwrap())))
}

/// First SOF frame size of a JPEG.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    if !b.starts_with(b"\xff\xd8") {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        if (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m) {
            return Some((u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32, u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32));
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if len < 2 {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// task-40: OfficeArtInlineSpContainer wrapping one blip (embedded PNG or
/// JPEG): SpContainer{Sp,OPT(pibBlip fBid=1),ClientData} + the blip record
/// in rgfb. recInstance for one-UID records: PNG 0x6E1, JPEG 0x46B.
fn inline_sp_container(image: &[u8]) -> Vec<u8> {
    let (rec, uid) = if image.starts_with(b"\xff\xd8") { (0xF01Bu16, 0x46Bu16) } else { (0xF01Eu16, 0x6E1u16) };
    let atom = |instance: u16, rtype: u16, body: &[u8]| -> Vec<u8> {
        let mut h = Vec::with_capacity(8 + body.len());
        h.extend_from_slice(&(instance << 4).to_le_bytes());
        h.extend_from_slice(&rtype.to_le_bytes());
        h.extend_from_slice(&(body.len() as u32).to_le_bytes());
        h.extend_from_slice(body);
        h
    };
    // Sp: spid=2, fGroup flag set (inline shapes live on the text layer).
    let sp = atom(0x0002, 0xF00A, &[2u32.to_le_bytes(), 0x20_04u32.to_le_bytes()].concat());
    let opt = atom(0x0003, 0xF00B, &[0x4104u16.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec()].concat()); // pibBlip: fBid, index 0
    let data = atom(0, 0xF011, &[]);
    let mut spc_body = Vec::new();
    spc_body.extend_from_slice(&sp);
    spc_body.extend_from_slice(&opt);
    spc_body.extend_from_slice(&data);
    let mut out = atom(0x000F, 0xF004, &spc_body);
    let mut blip_body = Vec::with_capacity(16 + image.len());
    blip_body.extend_from_slice(&uid.to_le_bytes());
    blip_body.extend_from_slice(image);
    out.extend_from_slice(&atom(rec, rec - 0xF000, &blip_body));
    out
}

/// task-40: PlfLst with two single-level LSTs — lsid 1 bullet (•, nfc
/// 0x17), lsid 2 arabic ("1.", nfc 0).
fn plf_lst() -> Vec<u8> {
    let lvl = |nfc: u8, text: &str, numbered: bool| -> Vec<u8> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let mut l = vec![0u8, 0]; // cbGrpprlChpx/cbGrpprlPapx prefixes
        l.extend_from_slice(&1u32.to_le_bytes()); // iStartAt
        l.push(nfc);
        l.push(0); // jc left, no flags
        // rgbxchNums: where the "%i" placeholder sits in xst (zero-
        // terminated); a bullet has none.
        let mut nums = [0xFFu8; 9];
        if numbered {
            nums[0] = 0;
            nums[1] = 0;
        }
        l.extend_from_slice(&nums);
        l.push(0); // ixchFollow tab
        l.extend_from_slice(&[0; 8]); // dxaSpace/dxaIndent
        l.extend_from_slice(&[0; 4]); // cb grpprl chpx/papx, ilvlRestartLim, grfhic
        // XstSz: byte count including this field itself.
        l.extend_from_slice(&((utf16.len() as u16) * 2 + 2).to_le_bytes());
        for u in utf16 {
            l.extend_from_slice(&u.to_le_bytes());
        }
        l
    };
    let lstf = |lsid: u32| -> Vec<u8> {
        let mut s = Vec::with_capacity(28);
        s.extend_from_slice(&lsid.to_le_bytes());
        s.extend_from_slice(&0u32.to_le_bytes()); // tplc
        s.extend_from_slice(&[0xFF; 18]); // rgistdPara = unused
        s.push(1); // fSimpleList
        s.push(0);
        s
    };
    let mut out = vec![];
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&lstf(1));
    out.extend_from_slice(&lvl(0x17, "\u{F0B7}\t", false));
    out.extend_from_slice(&lstf(2));
    out.extend_from_slice(&lvl(0x00, "%1.\t", true));
    out
}

/// task-40: PlfLfo pairing ilfo 1→lsid 1, ilfo 2→lsid 2 (no overrides).
fn plf_lfo() -> Vec<u8> {
    let mut out = 2u32.to_le_bytes().to_vec();
    for lsid in [1u32, 2] {
        out.extend_from_slice(&lsid.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&[0; 4]); // clfolvl=0 + reserved
    }
    out
}

/// A Plc of (cp, u16) pairs: n entries → n+1 cps then n 2-byte payloads.
fn plc16(rows: &[(u32, u16)], last_cp: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(rows.len() * 6 + 4);
    for (cp, _) in rows {
        v.extend_from_slice(&cp.to_le_bytes());
    }
    v.extend_from_slice(&last_cp.to_le_bytes());
    for (_, x) in rows {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v
}

pub fn export(doc: &Document) -> Vec<u8> {
    export_inner(doc, None)
}

/// Like `export`, resolving Image `src`s under `library_root`.
pub fn export_with(doc: &Document, library_root: Option<&std::path::Path>) -> Vec<u8> {
    export_inner(doc, library_root)
}

/// One FKP page holding `runs` (they must fit); returns the page.
fn fkp_page(runs: &[(u32, u32, Vec<u8>)], para: bool) -> [u8; 512] {
    let mut page = [0u8; 512];
    let entry = if para { 13 } else { 1 };
    let n = runs.len();
    let mut top = 511usize;
    for (k, (a, _, g)) in runs.iter().enumerate() {
        put32(&mut page, k * 4, *a);
        let data: Vec<u8> = if para {
            let mut d = 0u16.to_le_bytes().to_vec();
            d.extend_from_slice(g);
            if !d.len().is_multiple_of(2) { [vec![d.len().div_ceil(2) as u8], d].concat() } else { [vec![0, (d.len() / 2) as u8], d].concat() }
        } else {
            [vec![g.len() as u8], g.clone()].concat()
        };
        let off = if !para && g.is_empty() {
            0
        } else {
            let pos = (top - data.len()) & !1;
            page[pos..pos + data.len()].copy_from_slice(&data);
            top = pos;
            pos / 2
        };
        page[(n + 1) * 4 + k * entry] = off as u8;
    }
    put32(&mut page, n * 4, runs.last().map(|r| r.1).unwrap_or(0));
    page[511] = n as u8;
    page
}

/// How many of `runs` (from the start) fit one FKP page.
fn fit(runs: &[(u32, u32, Vec<u8>)], para: bool) -> usize {
    let entry = if para { 13 } else { 1 };
    let mut used = 4usize;
    let mut data = 0usize;
    for (k, (_, _, g)) in runs.iter().enumerate() {
        let d = if para { 2 + g.len() + 2 } else if g.is_empty() { 0 } else { g.len() + 2 };
        if used + 4 + entry + data + d + 1 > 511 || k == 120 {
            return k.max(1);
        }
        used += 4 + entry;
        data += d;
    }
    runs.len()
}

fn export_inner(doc: &Document, library_root: Option<&std::path::Path>) -> Vec<u8> {
    let base = pureoffice_opc::cfb_read::Cfb::open(BASE).expect("reference document");
    let mut word = base.stream("WordDocument").expect("WordDocument");
    let table_src = base.stream("1Table").expect("1Table");
    let mut flat = Flat::default();
    flat.root = library_root.map(|p| p.to_path_buf());
    flat.comment_map = doc.comments.iter().filter(|c| !c.resolved).map(|c| (c.id.clone(), c.text.clone())).collect();
    let title = doc.title.text.trim();
    if !title.is_empty() {
        flat.push(title, &Chp { bold: true, hps: 44, ..Default::default() });
        flat.mark(0x0D, Pap { jc: 1, outline: Some(0), ..Default::default() });
    }
    flat.blocks(&doc.blocks);
    if flat.paras.last().is_none_or(|p| flat.text[p.0] != 0x0D) {
        flat.mark(0x0D, Pap::default());
    }
    // task-40: footnote story after the main text — separator,
    // continuationSeparator and continuationNotice paragraphs, then each
    // note body as its own 0x02-led paragraph.
    let ccp_main = flat.text.len();
    let mut ftn_start: Vec<u32> = vec![];
    if !flat.notes.is_empty() {
        for _ in 0..3 {
            ftn_start.push(flat.text.len() as u32);
            flat.raw(0x02, &Chp { spec: true, ..Default::default() });
            flat.mark(0x0D, Pap::default());
        }
        for note in flat.notes.clone() {
            ftn_start.push(flat.text.len() as u32);
            flat.raw(0x02, &Chp { spec: true, ..Default::default() });
            flat.push(&note, &Chp::default());
            flat.mark(0x0D, Pap::default());
        }
    }
    let ccp_ftn = flat.text.len() - ccp_main;
    // task-40 批注: annotation story — each comment is a 0x02+0x05-led
    // paragraph whose body is the comment text.
    let mut atn_start: Vec<u32> = vec![];
    for body in flat.comments.clone() {
        atn_start.push(flat.text.len() as u32);
        flat.raw(0x02, &Chp { spec: true, ..Default::default() });
        flat.raw(0x05, &Chp { spec: true, ..Default::default() });
        flat.push(&body, &Chp::default());
        flat.mark(0x0D, Pap::default());
    }
    let ccp_atn = flat.text.len() - ccp_main - ccp_ftn;
    // PlcffndTxt: one FRD per footnote paragraph (separators first), each
    // numbering the index of its reference in PlcffndRef + 3 for
    // separator/continuation/notice. PlcffndRef holds the main-story refs.
    let fnd_txt: Vec<(u32, u16)> = ftn_start.iter().enumerate().map(|(i, &cp)| (cp, i as u16)).collect();
    let fnd_ref: Vec<(u32, u16)> = flat.fnd_refs.iter().enumerate().map(|(i, &cp)| (cp, (i + 3) as u16)).collect();
    let and_txt: Vec<(u32, u16)> = atn_start.iter().enumerate().map(|(i, &cp)| (cp, i as u16)).collect();
    let and_ref: Vec<(u32, u16)> = flat.and_refs.iter().enumerate().map(|(i, &cp)| (cp, i as u16)).collect();
    // WordDocument: the FIB area of the reference, then text, then FKPs.
    let text_fc = 0x800u32;
    word.truncate(text_fc as usize);
    word.resize(text_fc as usize, 0);
    for u in &flat.text {
        word.extend_from_slice(&u.to_le_bytes());
    }
    // ccp covers both stories; ccpText is the main story alone.
    let ccp = flat.text.len() as u32;
    let fc_of = |cp: usize| text_fc + cp as u32 * 2;
    // Character runs: merge equal neighbours.
    let mut chpx: Vec<(u32, u32, Vec<u8>)> = vec![];
    let mut cp = 0;
    while cp < flat.chp.len() {
        let mut end = cp + 1;
        while end < flat.chp.len() && flat.chp[end] == flat.chp[cp] {
            end += 1;
        }
        chpx.push((fc_of(cp), fc_of(end), flat.chp[cp].grpprl()));
        cp = end;
    }
    let mut papx: Vec<(u32, u32, Vec<u8>)> = vec![];
    let mut start = 0;
    for (mark, p) in &flat.paras {
        papx.push((fc_of(start), fc_of(mark + 1), p.grpprl()));
        start = mark + 1;
    }
    while !word.len().is_multiple_of(512) {
        word.push(0);
    }
    let bte_runs = |runs: &[(u32, u32, Vec<u8>)], para: bool, word: &mut Vec<u8>| -> Vec<(u32, u32, u32)> {
        let mut out = vec![];
        let mut i = 0;
        while i < runs.len() {
            let n = fit(&runs[i..], para);
            let page = fkp_page(&runs[i..i + n], para);
            let pn = (word.len() / 512) as u32;
            word.extend_from_slice(&page);
            out.push((runs[i].0, runs[i + n - 1].1, pn));
            i += n;
        }
        out
    };
    let bte_c = bte_runs(&chpx, false, &mut word);
    let bte_p = bte_runs(&papx, true, &mut word);
    // Table stream: the reference's kept structures, then ours.
    let mut table = table_src.clone();
    let plc_bte = |bte: &[(u32, u32, u32)]| -> Vec<u8> {
        let mut v = vec![];
        for (a, _, _) in bte {
            v.extend_from_slice(&a.to_le_bytes());
        }
        v.extend_from_slice(&bte.last().map(|b| b.1).unwrap_or(0).to_le_bytes());
        for (_, _, pn) in bte {
            v.extend_from_slice(&pn.to_le_bytes());
        }
        v
    };
    let mut clx = vec![2u8];
    let mut plc = vec![];
    plc.extend_from_slice(&0u32.to_le_bytes());
    plc.extend_from_slice(&ccp.to_le_bytes());
    plc.extend_from_slice(&0u16.to_le_bytes());
    plc.extend_from_slice(&text_fc.to_le_bytes());
    plc.extend_from_slice(&0u16.to_le_bytes());
    clx.extend_from_slice(&(plc.len() as u32).to_le_bytes());
    clx.extend_from_slice(&plc);
    // FIB geometry.
    let csw = u16_at(&word, 32) as usize;
    let lw = 34 + csw * 2;
    let cslw = u16_at(&word, lw) as usize;
    let fcl = lw + 2 + cslw * 4;
    let count = u16_at(&word, fcl) as usize;
    let pairs = fcl + 2;
    let sed_src = {
        let f = u32::from_le_bytes(word[pairs + SED * 8..pairs + SED * 8 + 4].try_into().unwrap()) as usize;
        let l = u32::from_le_bytes(word[pairs + SED * 8 + 4..pairs + SED * 8 + 8].try_into().unwrap()) as usize;
        table_src.get(f..f + l).map(|s| s.to_vec()).unwrap_or_default()
    };
    // PlcfSed: CPs [0, ccp] and the reference's one Sed.
    let mut sed = vec![];
    sed.extend_from_slice(&0u32.to_le_bytes());
    sed.extend_from_slice(&ccp.to_le_bytes());
    sed.extend_from_slice(sed_src.get(8..20).unwrap_or(&[0xFF; 12]));
    let place = |data: &[u8], table: &mut Vec<u8>| -> (u32, u32) {
        let at = table.len() as u32;
        table.extend_from_slice(data);
        (at, data.len() as u32)
    };
    let mut new: Vec<(usize, (u32, u32))> = vec![
        (SED, place(&sed, &mut table)),
        (BTE_CHPX, place(&plc_bte(&bte_c), &mut table)),
        (BTE_PAPX, place(&plc_bte(&bte_p), &mut table)),
        (CLX, place(&clx, &mut table)),
    ];
    // task-40: footnote PLCs and the list definitions our ilfo values use.
    if !ftn_start.is_empty() {
        new.push((FND_TXT, place(&plc16(&fnd_txt, (ccp_main + ccp_ftn) as u32), &mut table)));
        new.push((FND_REF, place(&plc16(&fnd_ref, ccp_main as u32), &mut table)));
    }
    if !atn_start.is_empty() {
        new.push((AND_TXT, place(&plc16(&and_txt, (ccp_main + ccp_ftn + ccp_atn) as u32), &mut table)));
        new.push((AND_REF, place(&plc16(&and_ref, ccp_main as u32), &mut table)));
    }
    new.push((PLF_LST, place(&plf_lst(), &mut table)));
    new.push((PLF_LFO, place(&plf_lfo(), &mut table)));
    for i in 0..count {
        let o = pairs + i * 8;
        if let Some((_, (f, l))) = new.iter().find(|n| n.0 == i) {
            put32(&mut word, o, *f);
            put32(&mut word, o + 4, *l);
        } else if !KEEP.contains(&i) {
            put32(&mut word, o + 4, 0);
        }
    }
    // FibRgLw97: cbMac, then ccpText, ccpFtn and ccpAtn (rest zero).
    let cb_mac = word.len() as u32;
    put32(&mut word, lw + 2, cb_mac);
    put32(&mut word, lw + 2 + 12, ccp_main as u32);
    put32(&mut word, lw + 2 + 16, ccp_ftn as u32);
    put32(&mut word, lw + 2 + 28, ccp_atn as u32);
    for k in 5..=10 {
        if k == 7 {
            continue;
        }
        put32(&mut word, lw + 2 + k * 4, 0);
    }
    // FibBase flags: not fast-saved (fComplex off), 1Table.
    // fcMin / fcMac (FibBase reserved5/6): older readers find the text here.
    put32(&mut word, 24, text_fc);
    put32(&mut word, 28, text_fc + ccp * 2);
    let flags = u16_at(&word, 0x0A) & !0x0004;
    word[0x0A..0x0C].copy_from_slice(&flags.to_le_bytes());
    // Version 3 (512-byte sectors), as Word 97–2003 writes.
    let mut c = cfb::CompoundFile::create_with_version(cfb::Version::V3, std::io::Cursor::new(vec![])).expect("cfb");
    let mut put = |name: &str, data: &[u8]| {
        if let Ok(mut s) = c.create_stream(name) {
            let _ = s.write_all(data);
        }
    };
    put("/WordDocument", &word);
    put("/1Table", &table);
    if !flat.data.is_empty() {
        put("/Data", &flat.data);
    }
    for name in ["\u{5}SummaryInformation", "\u{5}DocumentSummaryInformation"] {
        if let Some(s) = base.stream(name) {
            put(&format!("/{name}"), &s);
        }
    }
    let _ = c.flush();
    c.into_inner().into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_what_the_reader_reads() {
        let mut doc = Document::default();
        let mut p = RichText::default();
        p.push("普通文字，", Marks::default());
        p.push("加粗", Marks { bold: true, ..Default::default() });
        p.push(" and italic", Marks { italic: true, ..Default::default() });
        let mut c = Block::new(BlockKind::Text, RichText::plain("居中"));
        c.align = Align::Center;
        doc.blocks = vec![
            Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("年度报告")),
            Block::new(BlockKind::Text, p),
            c,
            crate::legacy::table_block(vec![vec!["一甲".into(), "一乙".into()], vec!["二甲".into(), "二乙".into()]]),
            Block::text("结尾"),
        ];
        // Enough text for several FKP pages.
        for i in 0..400 {
            doc.blocks.push(Block::new(BlockKind::Text, RichText::plain(format!("第 {i} 段：PureOffice 写出的 Word 97 文档。"))));
        }
        let bytes = export(&doc);
        if let Some(p) = std::env::var_os("PUREOFFICE_DUMP_DOC") {
            std::fs::write(p, &bytes).unwrap();
        }
        assert_eq!(pureoffice_opc::sniff(&bytes, "doc"), pureoffice_opc::FileKind::Doc);
        let back = crate::doc::import(&bytes).unwrap();
        let texts: Vec<&str> = back.blocks.iter().map(|b| b.text.text.as_str()).collect();
        assert_eq!(texts[0], "年度报告");
        let body = &back.blocks[1];
        assert_eq!(body.text.text, "普通文字，加粗 and italic");
        assert!(body.text.spans().any(|(r, m)| m.bold && &body.text.text[r] == "加粗"));
        assert!(body.text.spans().any(|(r, m)| m.italic && body.text.text[r].contains("italic")));
        assert_eq!(back.blocks[2].align, Align::Center);
        let BlockKind::Table(t) = &back.blocks[3].kind else { panic!("table expected, got {texts:?}") };
        assert_eq!(t.rows[1][1].blocks[0].text.text, "二乙");
        assert_eq!(back.blocks[4].text.text, "结尾");
        assert_eq!(back.blocks.last().unwrap().text.text, "第 399 段：PureOffice 写出的 Word 97 文档。");
    }

    /// task-40: footnotes (U+0002 + footnote story), list membership
    /// (sprmPIlfo + PlfLst/PlfLfo), and embedded pictures round-trip.
    #[test]
    fn notes_lists_and_pictures() {
        let dir = std::env::temp_dir().join("pureoffice-docwrite-test");
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        // 2×2 red PNG (IHDR fixed size data; CRC fields are ignored by our
        // sniffer but kept valid for image-rs).
        let png: Vec<u8> = {
            let raw: &[u8] = &[0, 0xff, 0, 0, 0, 0xff, 0, 0, 0];
            let mut z = vec![0x78, 0x01];
            let len = raw.len() as u16;
            z.extend_from_slice(&[0x01]);
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(raw);
            z.extend_from_slice(&0x001c_00f7u32.to_le_bytes());
            let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
            let mut chunk = |name: &[u8; 4], data: &[u8]| {
                p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                p.extend_from_slice(name);
                p.extend_from_slice(data);
                p.extend_from_slice(&[0; 4]);
            };
            chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]);
            chunk(b"IDAT", &z);
            chunk(b"IEND", &[]);
            p
        };
        std::fs::write(dir.join("assets/pic.png"), &png).unwrap();
        let mut t = RichText::default();
        t.push("带脚注的正文", Marks::default());
        let mut m = Marks::default();
        m.inline = Some(Inline { kind: InlineKind::Note(NoteBody { end: false, body: RichText::plain("脚注内容一") }), xml: String::new() });
        t.push("\u{fffc}", m);
        t.push("。", Marks::default());
        let mut c = RichText::default();
        c.push("被批注的", Marks { comment: Some("c1".into()), ..Default::default() });
        c.push("尾巴", Marks::default());
        c.push("删掉的话", Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: String::new(), author: String::new(), date: String::new() }), ..Default::default() });
        let doc = Document {
            comments: vec![Comment::new("c1", "我", "", "批注内容一")],
            blocks: vec![
                Block::new(BlockKind::Text, t),
                Block::new(BlockKind::Text, c),
                Block::new(BlockKind::Bullet, RichText::plain("无序项")),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("有序项")),
                Block::new(BlockKind::Image { src_kind: "path".into(), src: "assets/pic.png".into(), width: None, height: None, caption: None, crop: None, wrap: None }, RichText::default()),
            ],
            ..Default::default()
        };
        let bytes = export_with(&doc, Some(&dir));
        if let Some(p) = std::env::var_os("PUREOFFICE_DUMP_DOC") {
            std::fs::write(p, &bytes).unwrap();
        }
        let cfb = pureoffice_opc::cfb_read::Cfb::open(&bytes).expect("cfb");
        assert!(cfb.stream("Data").is_some(), "pictures need a Data stream");
        let back = crate::doc::import_opts(&bytes, &crate::doc::ImportOptions { library_root: Some(&dir) }).unwrap();
        let foot = &back.blocks[0];
        assert_eq!(foot.text.text, "带脚注的正文\u{fffc}。");
        let m = foot.text.spans().find_map(|(_, m)| m.inline.clone()).expect("footnote inline");
        let InlineKind::Note(n) = &m.kind else { panic!("note expected") };
        assert_eq!(n.body.text, "脚注内容一");
        let commented = &back.blocks[1];
        assert_eq!(commented.text.text, "被批注的尾巴删掉的话");
        assert_eq!(back.comments.len(), 1);
        assert_eq!(back.comments[0].text, "批注内容一");
        assert!(commented.text.spans().any(|(r, m)| m.comment.as_deref() == Some("c0") && &commented.text.text[r] == "被批注的"), "spans={:?}", commented.text.spans().map(|(r, _)| r).collect::<Vec<_>>());
        assert!(commented.text.spans().any(|(r, m)| m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del) && &commented.text.text[r] == "删掉的话"));
        assert!(matches!(back.blocks[2].kind, BlockKind::Bullet), "{:?}", back.blocks[2].kind);
        assert!(matches!(back.blocks[3].kind, BlockKind::Ordered { .. }), "{:?}", back.blocks[3].kind);
        let BlockKind::Image { src, .. } = &back.blocks[4].kind else { panic!("image expected, got {:?}", back.blocks[4].kind) };
        assert!(src.starts_with("assets/") && src.ends_with(".png"), "src={src}");
        let extracted = std::fs::read(dir.join(src)).unwrap();
        assert!(extracted.starts_with(b"\x89PNG"), "extracted {src} is not the PNG");
    }
}
