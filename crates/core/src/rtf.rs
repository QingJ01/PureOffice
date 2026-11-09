//! Rich Text Format: reading into blocks and writing a document out.
//! Covers what Word, WPS and TextEdit put in ordinary documents: paragraphs,
//! alignment, outline levels (headings), bold / italic / underline / strike,
//! font size, line breaks, tables (as rows of cells), Unicode (`\uN`) and
//! code-page text (`\'hh`, GBK under `\ansicpg936`). Pictures and fields
//! keep their visible result only.

use crate::model::*;

#[derive(Clone, Default)]
struct State {
    marks: Marks,
    /// Skip text (font table, stylesheet, info, `\*` destinations…).
    skip: bool,
    uc: usize,
}

struct Reader<'a> {
    src: &'a [u8],
    pos: usize,
    codepage: &'static encoding_rs::Encoding,
    blocks: Vec<Block>,
    para: RichText,
    align: Align,
    outline: Option<u8>,
    /// Bytes from `\'hh` waiting to be decoded together (multi-byte code pages).
    pending: Vec<u8>,
    /// The current table row's finished cells, and the rows so far.
    cells: Vec<String>,
    rows: Vec<Vec<String>>,
    in_table: bool,
}

pub fn import(bytes: &[u8]) -> Document {
    let mut r = Reader { src: bytes, pos: 0, codepage: encoding_rs::WINDOWS_1252, blocks: vec![], para: RichText::default(), align: Align::Left, outline: None, pending: vec![], cells: vec![], rows: vec![], in_table: false };
    r.run();
    r.end_para();
    r.flush_table();
    if r.blocks.is_empty() {
        r.blocks.push(Block::text(""));
    }
    Document { blocks: r.blocks, ..Default::default() }
}

impl Reader<'_> {
    fn flush_bytes(&mut self, st: &State) {
        if self.pending.is_empty() {
            return;
        }
        let (t, _, _) = self.codepage.decode(&self.pending);
        let t = t.into_owned();
        self.pending.clear();
        if !st.skip {
            self.para.push(&t, st.marks.clone());
        }
    }

    fn text(&mut self, s: &str, st: &State) {
        self.flush_bytes(st);
        if !st.skip && !s.is_empty() {
            self.para.push(s, st.marks.clone());
        }
    }

    fn end_para(&mut self) {
        // \par inside a table cell is a line break within the cell.
        if self.in_table {
            self.para.push("\n", Marks::default());
            return;
        }
        let text = std::mem::take(&mut self.para);
        let kind = match self.outline {
            Some(l) if l < 6 => BlockKind::Heading { level: l + 1, seq_auto: false },
            _ => BlockKind::Text,
        };
        let mut b = Block::new(kind, text);
        b.align = self.align;
        self.blocks.push(b);
    }

    fn flush_table(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        self.blocks.push(crate::legacy::table_block(std::mem::take(&mut self.rows)));
        self.in_table = false;
    }

    fn run(&mut self) {
        let mut stack: Vec<State> = vec![];
        let mut st = State { uc: 1, ..Default::default() };
        let mut skip_chars = 0usize;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            match c {
                b'{' => {
                    self.flush_bytes(&st);
                    stack.push(st.clone());
                    self.pos += 1;
                    // `{\*\dest …}`: an ignorable destination.
                    if self.src[self.pos..].starts_with(b"\\*") {
                        st.skip = true;
                    }
                }
                b'}' => {
                    self.flush_bytes(&st);
                    st = stack.pop().unwrap_or_default();
                    self.pos += 1;
                }
                b'\\' => {
                    self.pos += 1;
                    let Some(&n) = self.src.get(self.pos) else { break };
                    if n.is_ascii_alphabetic() {
                        let start = self.pos;
                        while self.pos < self.src.len() && self.src[self.pos].is_ascii_alphabetic() {
                            self.pos += 1;
                        }
                        let word = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("").to_string();
                        let pstart = self.pos;
                        if self.pos < self.src.len() && (self.src[self.pos] == b'-' || self.src[self.pos].is_ascii_digit()) {
                            self.pos += 1;
                            while self.pos < self.src.len() && self.src[self.pos].is_ascii_digit() {
                                self.pos += 1;
                            }
                        }
                        let param: Option<i32> = std::str::from_utf8(&self.src[pstart..self.pos]).ok().and_then(|s| s.parse().ok());
                        if self.src.get(self.pos) == Some(&b' ') {
                            self.pos += 1;
                        }
                        if word != "u" {
                            self.flush_bytes(&st);
                        }
                        if skip_chars > 0 && word != "u" {
                            skip_chars = 0;
                        }
                        self.control(&word, param, &mut st, &mut skip_chars);
                    } else {
                        self.pos += 1;
                        match n {
                            b'\'' => {
                                let hex = self.src.get(self.pos..self.pos + 2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                                self.pos += 2;
                                if skip_chars > 0 {
                                    skip_chars -= 1;
                                } else if let Some(b) = hex {
                                    self.pending.push(b);
                                }
                            }
                            b'~' => self.text("\u{a0}", &st),
                            b'_' => self.text("\u{2011}", &st),
                            b'-' => {}
                            b'\n' | b'\r' => self.end_para(),
                            other => self.text(&(other as char).to_string(), &st),
                        }
                    }
                }
                b'\r' | b'\n' => self.pos += 1,
                _ => {
                    let start = self.pos;
                    while self.pos < self.src.len() && !matches!(self.src[self.pos], b'{' | b'}' | b'\\' | b'\r' | b'\n') {
                        self.pos += 1;
                    }
                    let mut s = String::from_utf8_lossy(&self.src[start..self.pos]).into_owned();
                    while skip_chars > 0 && !s.is_empty() {
                        s.remove(0);
                        skip_chars -= 1;
                    }
                    self.text(&s, &st);
                }
            }
        }
    }

    fn control(&mut self, word: &str, param: Option<i32>, st: &mut State, skip_chars: &mut usize) {
        let on = param != Some(0);
        match word {
            "ansicpg" => {
                self.codepage = match param {
                    Some(936) => encoding_rs::GBK,
                    Some(950) => encoding_rs::BIG5,
                    Some(932) => encoding_rs::SHIFT_JIS,
                    Some(949) => encoding_rs::EUC_KR,
                    Some(1251) => encoding_rs::WINDOWS_1251,
                    _ => encoding_rs::WINDOWS_1252,
                }
            }
            "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header" | "footer" | "headerl" | "headerr" | "footerl" | "footerr" | "fldinst" | "themedata" | "colorschememapping" | "latentstyles" | "datastore" | "xmlnstbl" | "listtable" | "listoverridetable" | "rsidtbl" | "generator" | "pgdsctbl" | "object" | "shp" | "nonshppict" => st.skip = true,
            "par" | "sect" => self.end_para(),
            "line" => self.text("\n", st),
            "tab" => self.text("\t", st),
            "page" => self.end_para(),
            "pard" => {
                self.align = Align::Left;
                self.outline = None;
            }
            "plain" => st.marks = Marks::default(),
            "b" => st.marks.bold = on,
            "i" => st.marks.italic = on,
            "ul" | "uld" | "uldb" | "ulw" => st.marks.underline = on,
            "ulnone" => st.marks.underline = false,
            "strike" | "striked" => st.marks.strike = on,
            "fs" => st.marks.size = param.filter(|p| *p > 0 && *p != 24).map(|p| p as f32 / 2.),
            "qc" => self.align = Align::Center,
            "qr" => self.align = Align::Right,
            "qj" => self.align = Align::Justify,
            "ql" => self.align = Align::Left,
            "outlinelevel" => self.outline = param.map(|p| p.clamp(0, 8) as u8),
            "uc" => st.uc = param.unwrap_or(1).max(0) as usize,
            "u" => {
                if let Some(p) = param {
                    let cp = if p < 0 { p + 65536 } else { p } as u32;
                    if let Some(ch) = char::from_u32(cp) {
                        self.text(&ch.to_string(), st);
                    }
                    *skip_chars = st.uc;
                }
            }
            "intbl" => self.in_table = true,
            "cell" => {
                let t = std::mem::take(&mut self.para).text;
                self.cells.push(t.trim_end_matches('\n').to_string());
            }
            "row" => {
                let row = std::mem::take(&mut self.cells);
                if !row.is_empty() {
                    self.rows.push(row);
                }
            }
            "trowd" => self.in_table = true,
            "emdash" => self.text("—", st),
            "endash" => self.text("–", st),
            "bullet" => self.text("•", st),
            "lquote" => self.text("‘", st),
            "rquote" => self.text("’", st),
            "ldblquote" => self.text("“", st),
            "rdblquote" => self.text("”", st),
            _ => {}
        }
        // A paragraph after the last \row leaves the table.
        if word == "pard" && !self.rows.is_empty() && self.cells.is_empty() {
            let next = &self.src[self.pos..self.src.len().min(self.pos + 200)];
            if !next.windows(6).any(|w| w == b"\\intbl") {
                self.flush_table();
            }
        }
    }
}

// ---- writing

fn esc(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\line "),
            '\t' => out.push_str("\\tab "),
            '\u{fffc}' => {}
            c if (c as u32) < 0x80 => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{}?", *u as i16));
                }
            }
        }
    }
}

fn runs(t: &RichText, base_size: Option<f32>, out: &mut String) {
    for (range, m) in t.spans() {
        out.push_str("{\\plain");
        if m.bold {
            out.push_str("\\b");
        }
        if m.italic {
            out.push_str("\\i");
        }
        if m.underline {
            out.push_str("\\ul");
        }
        if m.strike {
            out.push_str("\\strike");
        }
        if let Some(s) = m.size.or(base_size) {
            out.push_str(&format!("\\fs{}", (s * 2.).round() as i32));
        }
        out.push(' ');
        esc(&t.text[range], out);
        out.push('}');
    }
}

fn blocks(bs: &[Block], out: &mut String) {
    let mut seq = 0;
    for b in bs {
        let align = match b.align { Align::Center => "\\qc", Align::Right => "\\qr", Align::Justify => "\\qj", Align::Left => "\\ql" };
        match &b.kind {
            BlockKind::Table(t) => {
                for row in &t.rows {
                    out.push_str("\\trowd\\trgaph108");
                    for (i, _) in row.iter().enumerate() {
                        out.push_str(&format!("\\clbrdrt\\brdrs\\clbrdrl\\brdrs\\clbrdrb\\brdrs\\clbrdrr\\brdrs\\cellx{}", (i + 1) * 2400));
                    }
                    for cell in row {
                        out.push_str("\\pard\\intbl ");
                        let text = cell.blocks.iter().map(|b| b.text.text.clone()).collect::<Vec<_>>().join("\n");
                        esc(&text, out);
                        out.push_str("\\cell ");
                    }
                    out.push_str("\\row\n");
                }
                out.push_str("\\pard\n");
                continue;
            }
            BlockKind::Divider | BlockKind::PageBreak => {
                out.push_str(if matches!(b.kind, BlockKind::PageBreak) { "\\page\n" } else { "\\pard\\brdrb\\brdrs\\brdrw10\\par\n" });
                continue;
            }
            _ => {}
        }
        out.push_str(&format!("\\pard{align}"));
        let size = match &b.kind {
            BlockKind::Heading { level, .. } => {
                out.push_str(&format!("\\outlinelevel{}\\b", level.saturating_sub(1)));
                Some([22., 16., 15., 14., 12., 12.][(*level as usize).clamp(1, 6) - 1])
            }
            _ => None,
        };
        out.push(' ');
        match &b.kind {
            BlockKind::Bullet => out.push_str("\\u8226? "),
            BlockKind::Ordered { seq: s } => {
                seq = s.unwrap_or(seq + 1);
                out.push_str(&format!("{seq}. "));
            }
            BlockKind::Todo { done } => out.push_str(if *done { "\\u9745? " } else { "\\u9744? " }),
            _ => {}
        }
        if !matches!(b.kind, BlockKind::Ordered { .. }) {
            seq = 0;
        }
        runs(&b.text, size, out);
        out.push_str("\\b0\\par\n");
        if !b.children.is_empty() {
            blocks(&b.children, out);
        }
    }
}

pub fn export(doc: &Document) -> String {
    let mut out = String::from("{\\rtf1\\ansi\\ansicpg936\\deff0\\uc1{\\fonttbl{\\f0\\fnil\\fcharset134 SimSun;}}\\f0\\fs24\n");
    let title = doc.title.text.trim();
    if !title.is_empty() {
        out.push_str("\\pard\\qc\\outlinelevel0\\b\\fs44 ");
        esc(title, &mut out);
        out.push_str("\\b0\\fs24\\par\n");
    }
    blocks(&doc.blocks, &mut out);
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wordpad_style_rtf() {
        let rtf = br"{\rtf1\ansi\ansicpg936\deff0{\fonttbl{\f0\fnil\fcharset134 \'cb\'ce\'cc\'e5;}}{\*\generator Riched20;}\pard\qc\outlinelevel0\b\fs44 \'b1\'ea\'cc\'e2\b0\fs24\par
\pard Hello \b bold\b0  and \i italic\i0 , \u20013?\u25991? \'d6\'d0\par
\trowd\cellx1000\cellx2000\pard\intbl A1\cell B1\cell\row\trowd\cellx1000\cellx2000\pard\intbl A2\cell B2\cell\row
\pard after\par}";
        let d = import(rtf);
        assert!(matches!(d.blocks[0].kind, BlockKind::Heading { level: 1, .. }));
        assert_eq!(d.blocks[0].text.text, "标题");
        assert_eq!(d.blocks[0].align, Align::Center);
        assert_eq!(d.blocks[1].text.text, "Hello bold and italic, 中文 中");
        let bold: Vec<_> = d.blocks[1].text.spans().filter(|(_, m)| m.bold).map(|(r, _)| d.blocks[1].text.text[r].to_string()).collect();
        assert_eq!(bold, vec!["bold"]);
        let BlockKind::Table(t) = &d.blocks[2].kind else { panic!("{:?}", d.blocks[2].kind) };
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[1][1].blocks[0].text.text, "B2");
        assert_eq!(d.blocks[3].text.text, "after");
    }

    #[test]
    fn round_trips_its_own_output() {
        let mut doc = Document::default();
        let mut h = Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("第一章"));
        h.align = Align::Center;
        let mut p = RichText::default();
        p.push("普通 ", Marks::default());
        p.push("加粗{x}", Marks { bold: true, ..Default::default() });
        doc.blocks = vec![h, Block::new(BlockKind::Text, p), crate::legacy::table_block(vec![vec!["a".into(), "b".into()]])];
        let back = import(export(&doc).as_bytes());
        assert!(matches!(back.blocks[0].kind, BlockKind::Heading { level: 2, .. }));
        assert_eq!(back.blocks[0].align, Align::Center);
        assert_eq!(back.blocks[1].text.text, "普通 加粗{x}");
        assert!(back.blocks[1].text.spans().any(|(r, m)| m.bold && &back.blocks[1].text.text[r] == "加粗{x}"));
        assert!(matches!(back.blocks[2].kind, BlockKind::Table(_)));
    }
}
