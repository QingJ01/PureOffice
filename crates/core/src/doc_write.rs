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
const SED: usize = 6;
const BTE_CHPX: usize = 12;
const BTE_PAPX: usize = 13;
const CLX: usize = 33;

#[derive(Clone, PartialEq, Default)]
struct Chp {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    hps: u16,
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
}

impl Flat {
    fn push(&mut self, s: &str, c: &Chp) {
        for u in s.encode_utf16() {
            let u = match u {
                0xFFFC => continue,
                0x0A => 0x0B,
                u if u < 0x20 && u != 0x09 => 0x20,
                u => u,
            };
            self.text.push(u);
            self.chp.push(c.clone());
        }
    }

    fn mark(&mut self, ch: u16, p: Pap) {
        self.text.push(ch);
        self.chp.push(Chp::default());
        self.paras.push((self.text.len() - 1, p));
    }

    fn rich(&mut self, t: &RichText, base: &Chp) {
        for (range, m) in t.spans() {
            let c = Chp { bold: base.bold || m.bold, italic: base.italic || m.italic, underline: m.underline, strike: m.strike, hps: m.size.map(|s| (s * 2.).round() as u16).unwrap_or(base.hps) };
            self.push(&t.text[range], &c);
        }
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
                BlockKind::Bullet => self.push("• ", &base),
                BlockKind::Ordered { seq: s } => {
                    seq = s.unwrap_or(seq + 1);
                    self.push(&format!("{seq}. "), &base);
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

pub fn export(doc: &Document) -> Vec<u8> {
    export_inner(doc)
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

fn export_inner(doc: &Document) -> Vec<u8> {
    let base = pureoffice_opc::cfb_read::Cfb::open(BASE).expect("reference document");
    let mut word = base.stream("WordDocument").expect("WordDocument");
    let table_src = base.stream("1Table").expect("1Table");
    let mut flat = Flat::default();
    let title = doc.title.text.trim();
    if !title.is_empty() {
        flat.push(title, &Chp { bold: true, hps: 44, ..Default::default() });
        flat.mark(0x0D, Pap { jc: 1, outline: Some(0), ..Default::default() });
    }
    flat.blocks(&doc.blocks);
    if flat.paras.last().is_none_or(|p| flat.text[p.0] != 0x0D) {
        flat.mark(0x0D, Pap::default());
    }
    // WordDocument: the FIB area of the reference, then text, then FKPs.
    let text_fc = 0x800u32;
    word.truncate(text_fc as usize);
    word.resize(text_fc as usize, 0);
    for u in &flat.text {
        word.extend_from_slice(&u.to_le_bytes());
    }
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
    let new: Vec<(usize, (u32, u32))> = vec![
        (SED, place(&sed, &mut table)),
        (BTE_CHPX, place(&plc_bte(&bte_c), &mut table)),
        (BTE_PAPX, place(&plc_bte(&bte_p), &mut table)),
        (CLX, place(&clx, &mut table)),
    ];
    for i in 0..count {
        let o = pairs + i * 8;
        if let Some((_, (f, l))) = new.iter().find(|n| n.0 == i) {
            put32(&mut word, o, *f);
            put32(&mut word, o + 4, *l);
        } else if !KEEP.contains(&i) {
            put32(&mut word, o + 4, 0);
        }
    }
    // FibRgLw97: cbMac, then ccpText and the other story lengths (zero).
    let cb_mac = word.len() as u32;
    put32(&mut word, lw + 2, cb_mac);
    put32(&mut word, lw + 2 + 12, ccp);
    for k in 4..=10 {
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
}
