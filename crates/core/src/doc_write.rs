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
const AND_TXT: usize = 5;
const END_REF: usize = 46;
const END_TXT: usize = 47;
const SED: usize = 6;
const BTE_CHPX: usize = 12;
const BTE_PAPX: usize = 13;
const CLX: usize = 33;
const PLF_LST: usize = 73;
const PLF_LFO: usize = 74;
/// The highest ilfo a paragraph can have.
const MAX_LFO: usize = 0x7FE;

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
    /// How many tables it is in.
    depth: u8,
    /// The end of a cell; of a row, with the row's cell layout.
    cell_end: bool,
    row_end: Option<usize>,
    /// task-40: list membership — 1-based ilfo (1=bullet LFO, one for each numbered list) and level.
    ilfo: u16,
    ilvl: u8,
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
            g.push(self.ilvl);
        }
        // sprmPFInTable and sprmPItap; the ends of cells and rows in an inner table are
        // paragraph marks that say so.
        if self.depth > 0 {
            g.extend_from_slice(&[0x16, 0x24, 1, 0x49, 0x66, self.depth, 0, 0, 0]);
        }
        if self.cell_end && self.depth > 1 {
            g.extend_from_slice(&[0x4B, 0x24, 1]);
        }
        if let Some(n) = self.row_end {
            g.extend_from_slice(&[if self.depth > 1 { 0x4C } else { 0x17 }, 0x24, 1]);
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
    /// The numbered lists, and how many containers and how many tables are around what is written.
    lists: Vec<List>,
    within: u32,
    depth: u8,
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
    end_refs: Vec<u32>,
    /// cp of each U+0005 annotation-reference char (comment close anchor).
    and_refs: Vec<u32>,
    /// Comment bodies in reference order.
    comments: Vec<Comment>,
    comment_ranges: std::collections::HashMap<String,(u32,u32)>,
    /// Footnote bodies in reference order (the note's text).
    notes: Vec<String>,
    endnotes: Vec<String>,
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
        self.paras.push((self.text.len() - 1, Pap { depth: self.depth, ..p }));
    }

    fn rich(&mut self, t: &RichText, base: &Chp) {
        for (range, m) in t.spans() {
            let start=self.text.len() as u32;
            let c = Chp { bold: m.bold || base.bold && !m.regular(), italic: base.italic || m.italic, underline: m.underline, strike: m.strike, hps: m.size.map(|s| (s * 2.).round() as u16).unwrap_or(base.hps), del: m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del), ins: m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins), ..Default::default() };
            // A run may carry an inline object (task-40: footnotes): split
            // at U+FFFC and emit each object as its special char.
            let mut rest = &t.text[range];
            while let Some(i) = rest.find('\u{fffc}') {
                self.push(&rest[..i], &c);
                let note_body = match &m.inline {
                    Some(Inline { kind: InlineKind::Note(n), .. }) => Some((n.end,n.body.text.clone())),
                    // Legacy DocxXML can carry an opaque OOXML note body.
                    Some(Inline { kind: InlineKind::Other { tag }, xml, .. }) if tag == "footnote"||tag=="endnote" => Some((tag=="endnote",crate::docx::import::xml_text(xml))),
                    _ => None,
                };
                if let Some((end,body)) = note_body {
                    if end {self.end_refs.push(self.text.len() as u32);self.endnotes.push(body);}
                    else {self.fnd_refs.push(self.text.len() as u32);self.notes.push(body);}
                    self.raw(0x02, &Chp { spec: true, ..c.clone() });
                }
                rest = &rest[i + 3..];
            }
            self.push(rest, &c);
            if let Some(id)=&m.comment {
                let end=self.text.len() as u32;
                self.comment_ranges.entry(id.clone()).and_modify(|r|r.1=end).or_insert((start,end));
            }
        }
    }

    fn anchor_comments(&mut self,comments:&[Comment]) -> Vec<(u32,u32)> {
        if comments.is_empty() {return vec![];}
        let last=self.text.len().saturating_sub(1) as u32;
        let mut ordered:Vec<_>=comments.iter().map(|c|(self.comment_ranges.get(&c.id).copied().unwrap_or((last,last)),c.clone())).collect();
        ordered.sort_by_key(|(r,_)|r.1);
        let insertions:Vec<_>=ordered.iter().map(|(r,_)|r.1).collect();
        let shift=|cp:u32|cp+insertions.partition_point(|&at|at<=cp) as u32;
        let text=std::mem::take(&mut self.text);let chp=std::mem::take(&mut self.chp);let mut next=0;
        for (cp,(u,c)) in text.into_iter().zip(chp).enumerate() {
            while insertions.get(next)==Some(&(cp as u32)) {
                self.and_refs.push(self.text.len() as u32);self.raw(5,&Chp {spec:true,..Default::default()});next+=1;
            }
            self.push_u16(u,&c);
        }
        for (cp,_) in &mut self.paras {*cp=shift(*cp as u32) as usize;}
        for cp in self.fnd_refs.iter_mut().chain(&mut self.end_refs) {*cp=shift(*cp);}
        let ranges=ordered.iter().enumerate().map(|(i,(r,_))| {
            if r.0==r.1 {(self.and_refs[i],self.and_refs[i])}
            else {(shift(r.0),r.1+insertions.partition_point(|&at|at<r.1) as u32)}
        }).collect();
        self.comments=ordered.into_iter().map(|(_,c)|c).collect();ranges
    }

    fn note_story(&mut self, end: bool) -> Vec<u32> {
        let bodies=if end {self.endnotes.clone()} else {self.notes.clone()};
        if bodies.is_empty() {return vec![];}
        let base=self.text.len();let mut cps=vec![];
        for body in bodies {
            cps.push((self.text.len()-base) as u32);
            self.raw(0x02,&Chp {spec:true,..Default::default()});
            self.push(&body,&Chp::default());self.mark(0x0D,Pap::default());
        }
        // MS-DOC 2.8.17/20: relative CPs, last range end, then an ignored sentinel.
        cps.push((self.text.len()-base) as u32);
        self.mark(0x0D,Pap::default());
        cps.push((self.text.len()-base) as u32);
        cps
    }

    /// Resolve an inline image into PICF data; missing images become plain text.
    fn image(&mut self, src: &str, width: Option<f32>, height: Option<f32>, jc: u8) {
        let Some(root) = self.root.clone() else {
            self.mark(0x0D, Pap { jc, ..Default::default() });
            return;
        };
        let pic = crate::store::own_file(&root, src)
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

    /// `depth`: how many list items are around them, `outer`: the numbered list of the innermost.
    fn blocks(&mut self, bs: &[Block], depth: usize, outer: Option<u16>) {
        // The running list, if the block before was in it, and its next number.
        let (mut list, mut next, mut fresh) = (None, 1, outer);
        for b in bs {
            let jc = match b.align { Align::Center => 1, Align::Right => 2, Align::Justify => 3, Align::Left => 0 };
            if !matches!(b.kind, BlockKind::Ordered { .. }) { list = None; }
            match &b.kind {
                BlockKind::Table(t) => {
                    (self.depth, self.within) = (self.depth + 1, self.within + 1);
                    for row in &t.rows {
                        for cell in row { self.cell(&cell.blocks); }
                        self.mark(self.cell_mark(), Pap { row_end: Some(row.len()), ..Default::default() });
                    }
                    (self.depth, self.within) = (self.depth - 1, self.within - 1);
                    continue;
                }
                BlockKind::PageBreak => {
                    if self.depth == 0 { self.mark(0x0C, Pap::default()); }
                    continue;
                }
                // Of these there is only what is in them.
                k if k.is_container() && b.text.is_empty() => {}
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
                // task-40: real list formatting instead of a literal bullet/number prefix.
                BlockKind::Bullet => (pap.ilfo, pap.ilvl) = (1, depth.min(8) as u8),
                BlockKind::Ordered { seq } => {
                    // Word counts a list on over what stands between its items, so each one here is
                    // one there. Only the first in an item can be a level of the list around it.
                    let number = seq.unwrap_or(if list.is_some() { next } else { 1 });
                    let own = list.filter(|_| number == next).or(fresh.filter(|_| number == 1 && depth < 9));
                    list = own.or_else(|| self.new_list(depth.min(8), number));
                    (next, fresh) = (number.saturating_add(1), None);
                    match list.filter(|id| *id > 0) {
                        Some(id) => (pap.ilfo, pap.ilvl) = (id, depth.min(8) as u8),
                        None => { self.push(&format!("{} ", crate::editor::core::ordered_marker(number, depth)), &base); list = Some(0); }
                    }
                }
                BlockKind::Todo { done } => self.push(if *done { "☑ " } else { "☐ " }, &base),
                _ => {}
            }
            match &b.kind {
                k if k.is_container() && b.text.is_empty() => {}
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
                let inner = if b.kind.is_list() { depth + 1 } else if b.kind.is_container() { 0 } else { depth };
                let within = u32::from(b.kind.is_container());
                self.within += within;
                self.blocks(&b.children, inner, list.filter(|_| b.kind.is_list()));
                self.within -= within;
            }
        }
    }

    /// What ends a cell or a row.
    fn cell_mark(&self) -> u16 { if self.depth > 1 { 0x0D } else { 0x07 } }

    /// A cell ends with its last paragraph, or with one more if there is none or a table is last.
    fn cell(&mut self, blocks: &[Block]) {
        let from = self.paras.len();
        self.blocks(blocks, 0, None);
        let end = self.cell_mark();
        match self.paras[from..].last_mut().filter(|(_, p)| p.depth == self.depth) {
            Some((at, p)) => (self.text[*at], p.cell_end) = (end, true),
            None => self.mark(end, Pap { cell_end: true, ..Default::default() }),
        }
    }

    /// The ilfo of another numbered list, if there can be one more.
    fn new_list(&mut self, level: usize, start: u32) -> Option<u16> {
        let id = self.lists.len() + 2;
        if id > MAX_LFO { return None }
        self.lists.push(List { level: level as u8, start, within: self.within });
        Some(id as u16)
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

/// A numbered list: the level it is at, the number it begins with, how many containers it is in.
#[derive(Clone, Copy)]
struct List { level: u8, start: u32, within: u32 }

/// PlfLst and what follows it, PlfLfo. The LVLs come after all LSTFs, and only these count
/// as the PlfLst (whose length is returned). The numbered lists are one to Word but for the
/// place where each begins; those in a container are another, or the one around would count
/// on from them.
fn list_tables(lists: &[List]) -> (Vec<u8>, usize, Vec<u8>) {
    let n = lists.iter().map(|l| l.within + 2).max().unwrap_or(1) as usize;
    let mut lst = (n as u16).to_le_bytes().to_vec();
    for id in 1..=n as u32 {
        lst.extend_from_slice(&id.to_le_bytes()); // lsid
        lst.extend_from_slice(&[0; 4]); // tplc
        lst.extend_from_slice(&[0xFF, 0x0F].repeat(9)); // rgistdPara: no styles
        lst.extend_from_slice(&[0, 0]); // nine levels, grfhic
    }
    let len = lst.len();
    for list in 0..n {
        for level in 0..9u16 {
            let kind = level as usize % 3;
            let (nfc, text) = if list == 0 { (0x17, vec![[0x2022, 0x25E6, 0x25AA][kind]]) } else { ([0, 4, 2][kind], vec![level, u16::from(b'.')]) };
            lst.extend_from_slice(&1u32.to_le_bytes()); // iStartAt
            lst.extend_from_slice(&[nfc, 0]); // left, no flags
            // rgbxchNums: where in the text its own number stands, from 1.
            lst.push(u8::from(list > 0));
            lst.extend_from_slice(&[0; 8]);
            lst.extend_from_slice(&[0; 9]); // ixchFollow: a tab; dxaIndentSav, unused
            let mut pap = vec![];
            for (sprm, twips) in [(0x840Fu16, 360 * (level as i16 + 1)), (0x8411, -360)] {
                pap.extend_from_slice(&sprm.to_le_bytes());
                pap.extend_from_slice(&twips.to_le_bytes());
            }
            lst.extend_from_slice(&[0, pap.len() as u8, 0, 0]); // cbGrpprlChpx, cbGrpprlPapx, ilvlRestartLim, grfhic
            lst.extend_from_slice(&pap);
            lst.extend_from_slice(&(text.len() as u16).to_le_bytes());
            lst.extend(text.iter().flat_map(|u| u.to_le_bytes()));
        }
    }
    let mut lfo = (lists.len() as u32 + 1).to_le_bytes().to_vec();
    for (lsid, changed) in std::iter::once((1, 0)).chain(lists.iter().map(|l| (l.within + 2, 1))) {
        lfo.extend_from_slice(&lsid.to_le_bytes());
        lfo.extend_from_slice(&[0; 8]);
        lfo.extend_from_slice(&[changed, 0, 0, 0]);
    }
    // An LFOData for each, with the LFOLVL: iStartAt, iLvl and fStartAt.
    lfo.extend_from_slice(&[0xFF; 4]);
    for l in lists {
        lfo.extend_from_slice(&[0xFF; 4]);
        lfo.extend_from_slice(&l.start.to_le_bytes());
        lfo.extend_from_slice(&[l.level | 0x10, 0, 0, 0]);
    }
    (lst, len, lfo)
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
    let title = doc.title.text.trim();
    if !title.is_empty() {
        flat.push(title, &Chp { bold: true, hps: 44, ..Default::default() });
        flat.mark(0x0D, Pap { jc: 1, outline: Some(0), ..Default::default() });
    }
    flat.blocks(&doc.blocks, 0, None);
    if flat.paras.last().is_none_or(|p| flat.text[p.0] != 0x0D) {
        flat.mark(0x0D, Pap::default());
    }
    let comment_ranges=flat.anchor_comments(&doc.comments);
    let ccp_main = flat.text.len();
    let fnd_txt=flat.note_story(false);
    let ccp_ftn = flat.text.len() - ccp_main;
    // PlcfandTxt CPs are relative to the annotation story.
    let mut atn_start: Vec<u32> = vec![];
    let atn_base=flat.text.len();
    for comment in flat.comments.clone() {
        atn_start.push((flat.text.len()-atn_base) as u32);
        flat.raw(0x05, &Chp { spec: true, ..Default::default() });
        flat.push(&comment.text, &Chp::default());
        flat.mark(0x0D, Pap::default());
    }
    if !atn_start.is_empty() {
        atn_start.push((flat.text.len()-atn_base) as u32);flat.mark(0x0D,Pap::default());
        atn_start.push((flat.text.len()-atn_base) as u32);
    }
    let ccp_atn = flat.text.len() - ccp_main - ccp_ftn;
    let end_txt=flat.note_story(true);
    let ccp_edn=flat.text.len()-ccp_main-ccp_ftn-ccp_atn;
    let fnd_ref: Vec<(u32,u16)>=flat.fnd_refs.iter().map(|&cp|(cp,1)).collect();
    let end_ref: Vec<(u32,u16)>=flat.end_refs.iter().map(|&cp|(cp,1)).collect();
    // PlcPcd's final CP includes one extra character when subdocuments exist.
    if ccp_ftn+ccp_atn+ccp_edn>0 {flat.mark(0x0D,Pap::default());}
    // WordDocument: the FIB area of the reference, then text, then FKPs.
    let text_fc = 0x800u32;
    word.truncate(text_fc as usize);
    word.resize(text_fc as usize, 0);
    for u in &flat.text {
        word.extend_from_slice(&u.to_le_bytes());
    }
    // ccp covers all stories; ccpText is the main story alone.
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
    let count=136;
    word[fcl..fcl+2].copy_from_slice(&(count as u16).to_le_bytes());
    let pairs = fcl + 2;
    word[pairs+count*8..pairs+count*8+6].copy_from_slice(&[2,0,1,1,0,0]);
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
    if !fnd_txt.is_empty() {
        new.push((FND_TXT, place(&fnd_txt.iter().flat_map(|cp|cp.to_le_bytes()).collect::<Vec<_>>(), &mut table)));
        new.push((FND_REF, place(&plc16(&fnd_ref, ccp_main as u32), &mut table)));
    }
    if !end_txt.is_empty() {
        new.push((END_TXT,place(&end_txt.iter().flat_map(|cp|cp.to_le_bytes()).collect::<Vec<_>>(),&mut table)));
        new.push((END_REF,place(&plc16(&end_ref,ccp_main as u32),&mut table)));
    }
    if !atn_start.is_empty() {
        new.push((AND_TXT,place(&atn_start.iter().flat_map(|cp|cp.to_le_bytes()).collect::<Vec<_>>(),&mut table)));
        for (index,bytes) in crate::doc_comments::tables(&flat.comments,&flat.and_refs,&comment_ranges,ccp_main as u32) {new.push((index,place(&bytes,&mut table)));}
    }
    let (lst, lst_len, lfo) = list_tables(&flat.lists);
    new.push((PLF_LST, (place(&lst, &mut table).0, lst_len as u32)));
    new.push((PLF_LFO, place(&lfo, &mut table)));
    for i in 0..count {
        let o = pairs + i * 8;
        if let Some((_, (f, l))) = new.iter().find(|n| n.0 == i) {
            put32(&mut word, o, *f);
            put32(&mut word, o + 4, *l);
        } else if !KEEP.contains(&i) {
            put32(&mut word, o + 4, 0);
        }
    }
    // FibRgLw97: cbMac and the emitted story lengths (unused stories zero).
    let cb_mac = word.len() as u32;
    put32(&mut word, lw + 2, cb_mac);
    put32(&mut word, lw + 2 + 12, ccp_main as u32);
    put32(&mut word, lw + 2 + 16, ccp_ftn as u32);
    put32(&mut word, lw + 2 + 28, ccp_atn as u32);
    put32(&mut word,lw+2+32,ccp_edn as u32);
    for k in 5..=10 {
        if k == 7||k==8 {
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
    use crate::editor::core::{ordered_marker, ordered_number};

    /// The items with their markers, nested ones after ">", and other text.
    fn outline(bs: &[Block], depth: usize) -> Vec<String> {
        let mut out = vec![];
        for (i, b) in bs.iter().enumerate() {
            let marker = match b.kind { BlockKind::Ordered { .. } => ordered_marker(ordered_number(bs, i), depth) + " ", BlockKind::Bullet => "• ".into(), _ => String::new() };
            out.push(format!("{}{marker}{}", ">".repeat(depth), b.text.text));
            out.extend(outline(&b.children, if b.kind.is_list() { depth + 1 } else { depth }));
        }
        out
    }

    /// Word counts a list on over what stands between its items, so a list that begins again,
    /// or with a number of its own, is another one in the file.
    #[test]
    fn every_list_has_its_own_numbers() {
        let item = |t: &str| Block::new(BlockKind::Ordered { seq: None }, RichText::plain(t));
        let at = |n: u32, t: &str| Block::new(BlockKind::Ordered { seq: Some(n) }, RichText::plain(t));
        let dot = |t: &str| Block::new(BlockKind::Bullet, RichText::plain(t));
        let doc = Document { blocks: vec![
            item("a"), item("b").with_children(vec![item("ba"), item("bb").with_children(vec![item("bba")]), at(5, "be")]), item("c").with_children(vec![item("ca"), dot("c•").with_children(vec![item("c•a")])]),
            Block::text("x"), item("a"), item("b"), Block::text("y"), at(3, "c"), item("d"), at(9, "i"), dot("•").with_children(vec![dot("••"), item("•a"), item("•b")]), item("a"),
        ], ..Default::default() };
        let back = crate::doc::import(&export(&doc)).unwrap();
        assert_eq!(outline(&back.blocks, 0), outline(&doc.blocks, 0));
        assert_eq!(outline(&back.blocks, 0)[..8], ["1. a", "2. b", ">a. ba", ">b. bb", ">>i. bba", ">e. be", "3. c", ">a. ca"]);
        // A list in a 引用 in an item, of which only the text is kept.
        let doc = Document { blocks: vec![item("a").with_children(vec![Block::new(BlockKind::Quote, RichText::default()).with_children(vec![at(4, "q"), item("r")])]), item("b")], ..Default::default() };
        assert_eq!(outline(&crate::doc::import(&export(&doc)).unwrap().blocks, 0), ["1. a", "4. q", "5. r", "2. b"]);
        // What a file can have no list for has its number in the text.
        let many = Document { blocks: (0..MAX_LFO).flat_map(|i| [item(&format!("n{i}")), Block::text("x")]).collect(), ..Default::default() };
        let back = crate::doc::import(&export(&many)).unwrap();
        assert_eq!((outline(&back.blocks[MAX_LFO * 2 - 4..], 0)), ["1. n2044", "x", "1. n2045", "x"]);
        assert!(matches!(back.blocks[MAX_LFO * 2 - 4].kind, BlockKind::Ordered { .. }) && matches!(back.blocks[MAX_LFO * 2 - 2].kind, BlockKind::Text));
    }

    /// A cell has paragraphs like the body: lists with their numbers and levels, what is in a
    /// 引用, and tables of its own.
    #[test]
    fn cells_keep_their_paragraphs() {
        let item = |t: &str| Block::new(BlockKind::Ordered { seq: None }, RichText::plain(t));
        let dot = |t: &str| Block::new(BlockKind::Bullet, RichText::plain(t));
        let table = |rows: Vec<Vec<Vec<Block>>>| crate::legacy::cells_table_block(rows);
        let mut title = Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("题"));
        title.align = Align::Center;
        let inner = table(vec![vec![vec![item("x"), item("y")], vec![Block::text("")]], vec![vec![table(vec![vec![vec![Block::text("最里")]]])], vec![dot("z")]]]);
        let doc = Document { blocks: vec![
            item("一"), item("二"),
            table(vec![
                vec![vec![title, item("a").with_children(vec![dot("a•"), item("aa")]), item("b")], vec![Block::text("甲"), Block::text(""), Block::text("乙\n丙")]],
                vec![vec![Block::new(BlockKind::Quote, RichText::default()).with_children(vec![Block::text("引"), item("q")])], vec![Block::text("前"), inner, Block::text("后")]],
            ]),
            Block::new(BlockKind::Ordered { seq: Some(3) }, RichText::plain("三")), item("四"),
        ], ..Default::default() };
        let back = crate::doc::import(&export(&doc)).unwrap();
        fn cells(b: &Block) -> Vec<Vec<Vec<String>>> {
            let BlockKind::Table(t) = &b.kind else { panic!("a table, not {:?}", b.kind) };
            t.rows.iter().map(|r| r.iter().map(|c| outline(&c.blocks, 0)).collect()).collect()
        }
        assert_eq!(outline(&back.blocks, 0), ["1. 一", "2. 二", "", "3. 三", "4. 四"]);
        assert_eq!(cells(&back.blocks[2]), [
            [vec!["题", "1. a", ">• a•", ">a. aa", "2. b"], vec!["甲", "", "乙\n丙"]],
            [vec!["引", "1. q"], vec!["前", "", "后"]],
        ].map(|r| r.map(|c| c.into_iter().map(String::from).collect::<Vec<_>>()).to_vec()));
        let BlockKind::Table(t) = &back.blocks[2].kind else { unreachable!() };
        assert!(matches!((&t.rows[0][0].blocks[0].kind, t.rows[0][0].blocks[0].align), (BlockKind::Heading { level: 2, .. }, Align::Center)));
        let inner = &t.rows[1][1].blocks[1];
        assert_eq!(cells(inner), [[vec!["1. x", "2. y"], vec![""]], [vec![""], vec!["• z"]]].map(|r| r.map(|c| c.into_iter().map(String::from).collect::<Vec<_>>()).to_vec()));
        let BlockKind::Table(t) = &inner.kind else { unreachable!() };
        assert_eq!(cells(&t.rows[1][0].blocks[0]), [[["最里".to_string()]]]);
        assert_eq!(outline(&crate::doc::import(&export(&back)).unwrap().blocks, 0), outline(&back.blocks, 0));
    }

    /// The tables of the lists as [MS-DOC] has them: the LVLs after all LSTFs, which alone
    /// count as the PlfLst, and lists that share their numbers but where one begins again.
    #[test]
    fn list_tables_are_as_word_has_them() {
        let list = |level, start, within| List { level, start, within };
        let (lst, len, lfo) = list_tables(&[list(0, 1, 0), list(1, 7, 1), list(0, 3, 0)]);
        assert_eq!((len, lst.len(), lfo.len()), (2 + 3 * 28, 2 + 3 * 28 + 9 * (28 + 8 + 2) * 3 + 9 * (2 + 4 + 4), 4 + 4 * 16 + 4 * 4 + 3 * 8));
        // The second level of the third one: from 1, small letters, "%2.", its number first in the text.
        let at = len + 9 * 40 + 9 * 42 + 42;
        assert_eq!(&lst[at..at + 7], [1, 0, 0, 0, 4, 0, 1]);
        assert_eq!(&lst[at + 36..at + 42], [2, 0, 1, 0, b'.', 0]);
        // The third list, in a container: one level changed, the second, from 7.
        assert_eq!((&lfo[4 + 32..4 + 36], lfo[4 + 32 + 12]), (&[3, 0, 0, 0][..], 1));
        assert_eq!(&lfo[4 + 64 + 4 + 12..][..12], [255, 255, 255, 255, 7, 0, 0, 0, 0x11, 0, 0, 0]);
        let read = |lfo: &[u8], items: &[(u16, usize)]| crate::doc::list_numbers(&[&lst[..], lfo].concat(), (0, len as u32), (lst.len() as u32, lfo.len() as u32), items);
        assert_eq!(read(&lfo, &[(2, 0), (2, 0), (3, 1), (3, 1), (2, 0), (2, 1), (4, 0), (4, 0)]), [1, 2, 7, 8, 3, 1, 3, 4]);
        // A file of Word's: two LFOs of one list, the second beginning again with 4.
        let mut own = 2u32.to_le_bytes().to_vec();
        for n in [0u8, 1] { own.extend_from_slice(&2u32.to_le_bytes()); own.extend_from_slice(&[0; 8]); own.extend_from_slice(&[n, 0, 0, 0]); }
        own.extend_from_slice(&[0xFF; 8]);
        own.extend_from_slice(&[4, 0, 0, 0, 0x10, 0, 0, 0]);
        assert_eq!(read(&own, &[(1, 0), (1, 0), (1, 1), (2, 0), (2, 1), (2, 0), (1, 0)]), [1, 2, 1, 4, 1, 5, 6]);
    }

    fn notes(doc: &Document) -> Vec<(bool,String)> {
        fn collect(bs: &[Block],out: &mut Vec<(bool,String)>) {
            for b in bs {
                for (r,m) in b.text.spans() {if let Some(Inline {kind:InlineKind::Note(n),..})=&m.inline {for _ in b.text.text[r].matches('\u{fffc}') {out.push((n.end,n.body.text.clone()));}}}
                if let BlockKind::Table(t)=&b.kind {for row in &t.rows {for c in row {collect(&c.blocks,out);}}}
                collect(&b.children,out);
            }
        }
        let mut out=vec![];collect(&doc.blocks,&mut out);out
    }

    #[test]
    fn notes_unicode_tables_and_standard_positions_round_trip() {
        let mut b=Block::text("前😀");b.text.push("粗",Marks {bold:true,..Default::default()});
        let note=|end,body|Marks {inline:Some(crate::docxml::to_inline(InlineKind::Note(NoteBody {end,body:RichText::plain(body)}))),..Default::default()};
        for (end,body) in [(true,"尾一😀\n续行"),(false,"脚一😀\n续行"),(true,""),(false,"脚二")] {b.text.push("\u{fffc}",note(end,body));}
        let mut table=crate::legacy::table_block(vec![vec!["格😀".into()]]);
        if let BlockKind::Table(t)=&mut table.kind {t.rows[0][0].blocks[0].text.push("\u{fffc}",note(true,"表内尾注"));}
        let mut c=Block::text("");c.text.push("批注锚点",Marks {comment:Some("c1".into()),..Default::default()});
        let doc=Document {blocks:vec![b,table,c],comments:vec![Comment::new("c1","作者","","批注😀")],..Default::default()};
        let bytes=export(&doc);let back=crate::doc::import(&bytes).unwrap();
        assert_eq!(notes(&back),notes(&doc));
        assert_eq!(back.blocks[0].text.text,doc.blocks[0].text.text);
        assert!(back.blocks[0].text.spans().any(|(r,m)|m.bold&&&back.blocks[0].text.text[r]=="粗"));
        assert_eq!(back.comments[0].text,"批注😀");
        assert_eq!(notes(&crate::doc::import(&export(&back)).unwrap()),notes(&doc));
        let report=crate::compatibility::report(&doc,pureoffice_opc::FileKind::Doc);
        assert!(report.has("writer.notes"));assert!(!report.has("writer.inline"));
        let cfb=pureoffice_opc::cfb_read::Cfb::open(&bytes).unwrap();
        let w=cfb.stream("WordDocument").unwrap();let t=cfb.stream("1Table").unwrap();
        let u=|b:&[u8],i:usize|u32::from_le_bytes(b[i..i+4].try_into().unwrap());
        let lw=34+u16_at(&w,32) as usize*2;let pairs=lw+2+u16_at(&w,lw) as usize*4+2;
        let part=|i:usize|{let at=u(&w,pairs+i*8) as usize;let len=u(&w,pairs+i*8+4) as usize;&t[at..at+len]};
        let main=u(&w,lw+2+12);let ftn=u(&w,lw+2+16);let atn=u(&w,lw+2+28);let edn=u(&w,lw+2+32);
        let fc=u(&w,24) as usize;
        for (reference,text,len,base,count) in [(FND_REF,FND_TXT,ftn,main,2),(END_REF,END_TXT,edn,main+ftn+atn,3)] {
            let r=part(reference);let p=part(text);
            assert_eq!(r.len(),count*6+4);assert_eq!(p.len(),(count+2)*4);
            assert_eq!(u(p,0),0);assert_eq!(u(p,count*4),len-1);assert_eq!(u(p,(count+1)*4),len);
            for i in 0..count {
                let cp=u(r,i*4);assert!(cp<main);
                assert_eq!(u16_at(&w,fc+cp as usize*2),2);
                assert_ne!(u16_at(r,(count+1)*4+i*2),0);
                let start=u(p,i*4);let end=u(p,(i+1)*4);assert!(start<end);
                assert_eq!(u16_at(&w,fc+(base+start) as usize*2),2);
                assert_eq!(u16_at(&w,fc+(base+end-1) as usize*2),13);
            }
        }
        assert_eq!(u(part(CLX),9),main+ftn+atn+edn+1);
        // Split the main-story surrogate pair across two Pcds without changing text.
        let mut clx=vec![2u8];let mut pieces=vec![];
        for cp in [0u32,2,main+ftn+atn+edn+1] {pieces.extend_from_slice(&cp.to_le_bytes());}
        for offset in [fc as u32,fc as u32+4] {
            pieces.extend_from_slice(&0u16.to_le_bytes());pieces.extend_from_slice(&offset.to_le_bytes());pieces.extend_from_slice(&0u16.to_le_bytes());
        }
        clx.extend_from_slice(&(pieces.len() as u32).to_le_bytes());clx.extend_from_slice(&pieces);
        let mut word=w.clone();let mut table=t.clone();
        put32(&mut word,pairs+CLX*8,table.len() as u32);put32(&mut word,pairs+CLX*8+4,clx.len() as u32);table.extend(clx);
        let mut split=cfb::CompoundFile::create_with_version(cfb::Version::V3,std::io::Cursor::new(vec![])).unwrap();
        for name in cfb.names() {
            if let Some(data)=cfb.stream(name) {
                let data=match name {"WordDocument"=>&word,"1Table"=>&table,_=>&data};
                split.create_stream(format!("/{name}")).unwrap().write_all(data).unwrap();
            }
        }
        split.flush().unwrap();let split=crate::doc::import(&split.into_inner().into_inner()).unwrap();
        assert_eq!(split.blocks[0].text,back.blocks[0].text);assert_eq!(notes(&split),notes(&doc));
    }

    #[test]
    fn comments_standard_metadata_ranges_and_legacy_round_trip() {
        let mut a=Block::text("前😀 ");
        a.text.push("甲😀",Marks {comment:Some("a".into()),bold:true,..Default::default()});
        a.text.push("乙",Marks {comment:Some("a".into()),italic:true,..Default::default()});
        let mut b=Block::text("");b.text.push("跨段",Marks {comment:Some("a".into()),..Default::default()});b.text.push(" 普通",Marks::default());
        for end in [false,true] {b.text.push("\u{fffc}",Marks {inline:Some(crate::docxml::to_inline(InlineKind::Note(NoteBody {end,body:RichText::plain(if end {"尾注"} else {"脚注"})}))),..Default::default()});}
        let mut table=crate::legacy::table_block(vec![vec!["表内锚".into()]]);
        if let BlockKind::Table(t)=&mut table.kind {t.rows[0][0].blocks[0].text.update_marks(0.."表内锚".len(),|m|m.comment=Some("b".into()));}
        let mut unanchored=Comment::new("c","作者丙","2026-11-10","未定位正文");unanchored.resolved=true;
        let doc=Document {blocks:vec![a,b,table],comments:vec![Comment::new("a","甲乙丙丁戊己庚辛😀","2024-02-29T13:45:00","正文😀\n第二段"),Comment::new("b","作者乙","2026-11-09",""),unanchored],..Default::default()};
        let bytes=export(&doc);let back=crate::doc::import(&bytes).unwrap();
        assert_eq!(back.comments.len(),3);assert_eq!(notes(&back),notes(&doc));
        for (a,b) in doc.comments.iter().zip(&back.comments) {assert_eq!((&a.author,&a.date,&a.text),(&b.author,&b.date,&b.text));assert!(!b.resolved);}
        let anchor=|b:&Block,id:&str| b.text.spans().filter(|(_,m)|m.comment.as_deref()==Some(id)).map(|(r,_)|b.text.text[r].to_string()).collect::<String>();
        assert_eq!(anchor(&back.blocks[0],&back.comments[0].id),"甲😀乙");
        assert_eq!(anchor(&back.blocks[1],&back.comments[0].id),"跨段");
        assert!(back.blocks[0].text.spans().any(|(r,m)|m.bold&&&back.blocks[0].text.text[r]=="甲😀"));
        assert!(back.blocks[0].text.spans().any(|(r,m)|m.italic&&&back.blocks[0].text.text[r]=="乙"));
        let BlockKind::Table(t)=&back.blocks[2].kind else {panic!("table")};
        assert_eq!(anchor(&t.rows[0][0].blocks[0],&back.comments[1].id),"表内锚");
        let twice=crate::doc::import(&export(&back)).unwrap();
        assert_eq!(back.comments,twice.comments);assert_eq!(notes(&back),notes(&twice));
        let cfb=pureoffice_opc::cfb_read::Cfb::open(&bytes).unwrap();let w=cfb.stream("WordDocument").unwrap();let t=cfb.stream("1Table").unwrap();
        let u=|b:&[u8],p:usize|u32::from_le_bytes(b[p..p+4].try_into().unwrap());
        let lw=34+u16_at(&w,32) as usize*2;let pairs=lw+2+u16_at(&w,lw) as usize*4+2;
        let part=|i:usize|{let at=u(&w,pairs+i*8) as usize;let len=u(&w,pairs+i*8+4) as usize;&t[at..at+len]};
        assert_eq!(u16_at(&w,pairs-2),136);assert_eq!(u16_at(&w,pairs+136*8),2);assert_eq!(u16_at(&w,pairs+136*8+2),0x101);
        let refs=part(4);let txt=part(5);let extra=part(112);let main=u(&w,lw+2+12);let atn=u(&w,lw+2+28);let base=main+u(&w,lw+2+16);let fc=u(&w,24) as usize;
        assert_eq!(refs.len(),3*34+4);assert_eq!(txt.len(),5*4);assert_eq!(extra.len(),3*18);
        assert_eq!(u(txt,0),0);assert_eq!(u(txt,12),atn-1);assert_eq!(u(txt,16),atn);
        for i in 0..3 {
            assert_eq!(u16_at(&w,fc+u(refs,i*4) as usize*2),5);
            assert_eq!(u16_at(&w,fc+(base+u(txt,i*4)) as usize*2),5);
            assert_eq!(u16_at(&w,fc+(base+u(txt,(i+1)*4)-1) as usize*2),13);
            assert_eq!(u16_at(refs,16+i*30+20),i as u16);
            assert_eq!(&extra[i*18+4..(i+1)*18],&[0;14]);
        }
        assert_eq!(u16_at(refs,16),8,"initials cannot split a surrogate pair");
        assert_eq!(u(refs,16+2*30+26),u32::MAX,"unanchored comment is a point reference");
        assert_eq!(u(extra,0),45|(13<<6)|(29<<11)|(2<<16)|(124<<20)|(4<<29));
        assert_eq!(part(37).len(),6+2*12);assert_eq!(u16_at(part(37),4),10);assert_eq!(part(42).len(),2*8+4);assert_eq!(part(43).len(),3*4);
        let rebuild=|table:&[u8]| {
            let mut c=cfb::CompoundFile::create_with_version(cfb::Version::V3,std::io::Cursor::new(vec![])).unwrap();
            for (name,data) in [("/WordDocument",&w[..]),("/1Table",table)] {c.create_stream(name).unwrap().write_all(data).unwrap();}
            c.flush().unwrap();c.into_inner().into_inner()
        };
        let mut broken=t.clone();let start=u(&w,pairs+42*8) as usize;put32(&mut broken,start,2);
        assert!(crate::doc::import(&rebuild(&broken)).is_err(),"bookmark cannot split a surrogate pair");
        let mut broken=t.clone();let owner=u(&w,pairs+4*8) as usize+16+20;broken[owner..owner+2].copy_from_slice(&99u16.to_le_bytes());
        assert!(crate::doc::import(&rebuild(&broken)).is_err(),"invalid author index");
        let legacy=crate::doc::import(include_bytes!("../tests/fixtures/legacy-comments.doc")).unwrap();
        assert_eq!(legacy.comments.iter().map(|c|c.text.as_str()).collect::<Vec<_>>(),vec!["旧正文一😀\n第二行","旧正文二"]);
        assert!(legacy.comments.iter().all(|c|c.author.is_empty()&&c.date.is_empty()));
        assert_eq!(anchor(&legacy.blocks[0],&legacy.comments[0].id),"批注一锚点");
        assert_eq!(anchor(&legacy.blocks[0],&legacy.comments[1].id),"批注二锚点");
        assert_eq!(legacy.comments,crate::doc::import(&export(&legacy)).unwrap().comments);
    }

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
