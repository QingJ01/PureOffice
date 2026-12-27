//! Rich Text Format: reading into blocks and writing a document out.
//! Covers what Word, WPS and TextEdit put in ordinary documents: paragraphs,
//! alignment, indents and spacing, outline levels (headings), bold / italic /
//! underline / strike, fonts, sizes and colours, line breaks, tables (as rows
//! of cells), Unicode (`\uN`) and code-page text (`\'hh`, GBK under
//! `\ansicpg936`). Pictures and fields keep their visible result only.

use crate::model::*;

#[derive(Clone, Default)]
struct State {
    marks: Marks,
    /// Skip text (font table, stylesheet, info, `\*` destinations…).
    skip: bool,
    /// In the font table: what follows `\fN` is its name.
    fonts: bool,
    uc: usize,
    /// Half points; 24 where nothing is said.
    size: i32,
}

struct Reader<'a> {
    src: &'a [u8],
    pos: usize,
    codepage: &'static encoding_rs::Encoding,
    blocks: Vec<Block>,
    para: RichText,
    align: Align,
    set: Paragraph,
    /// `\sl`, and whether it is a multiple (`\slmult1`) of a line.
    line: (i32, bool),
    outline: Option<u8>,
    /// `\fN` and its name.
    fonts: Vec<(i32, String)>,
    colors: Vec<Option<u32>>,
    /// Bytes from `\'hh` waiting to be decoded together (multi-byte code pages).
    pending: Vec<u8>,
    /// The current table row's finished cells, and the rows so far.
    cells: Vec<RichText>,
    rows: Vec<Vec<RichText>>,
    in_table: bool,
}

/// The writer's body text in half points (五号), and its headings in points.
const BODY: i32 = 21;
const HEADINGS: [f32; 6] = [22., 16., 15., 14., 12., 12.];

pub fn import(bytes: &[u8]) -> Document {
    let mut r = Reader { src: bytes, pos: 0, codepage: encoding_rs::WINDOWS_1252, blocks: vec![], para: RichText::default(), align: Align::Left, set: Paragraph::default(), line: (0, false), outline: None, fonts: vec![], colors: vec![], pending: vec![], cells: vec![], rows: vec![], in_table: false };
    r.run();
    // The last `\par` ends the last paragraph; there is none after it.
    if !r.para.is_empty() { r.end_para(); }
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
        self.push(&t, st);
    }

    fn text(&mut self, s: &str, st: &State) {
        self.flush_bytes(st);
        self.push(s, st);
    }

    fn push(&mut self, s: &str, st: &State) {
        if st.fonts {
            if let Some((_, name)) = self.fonts.last_mut() { name.push_str(s); }
        } else if !st.skip && !s.is_empty() {
            self.para.push(s, Marks { size: (st.size != BODY).then_some(st.size as f32 / 2.), ..st.marks.clone() });
        }
    }

    fn color(&self, n: Option<i32>) -> Option<u32> { self.colors.get(usize::try_from(n?).ok()?).copied().flatten() }

    /// `\colortbl;\red0\green0\blue0;…`: what is before the first `;` is the automatic one.
    fn read_colors(&mut self) {
        let end = self.src[self.pos..].iter().position(|b| *b == b'}').map_or(self.src.len(), |i| self.pos + i);
        let text = String::from_utf8_lossy(&self.src[self.pos..end]).into_owned();
        self.colors = text.trim_end().trim_end_matches(';').split(';').map(|c| {
            let part = |k: &str| c.split('\\').find_map(|w| w.trim().strip_prefix(k)?.parse::<u8>().ok());
            Some((part("red")? as u32) << 16 | (part("green")? as u32) << 8 | part("blue")? as u32)
        }).collect();
    }

    fn end_para(&mut self) {
        // \par inside a table cell is a line break within the cell.
        if self.in_table {
            self.para.push("\n", Marks::default());
            return;
        }
        let mut text = std::mem::take(&mut self.para);
        // A heading is bold and large by itself.
        if let Some(size) = self.outline.and_then(|l| HEADINGS.get(l as usize)) {
            let len = text.len();
            text.update_marks(0..len, |m| {
                if m.size == Some(*size) { m.size = None; }
                if !std::mem::take(&mut m.bold) { m.set_regular(true); }
            });
        }
        let kind = match self.outline {
            Some(l) if l < 6 => BlockKind::Heading { level: l + 1, seq_auto: false },
            _ => BlockKind::Text,
        };
        let mut b = Block::new(kind, text);
        b.align = self.align;
        b.para = self.set;
        match self.line {
            (0, _) => {}
            (n, true) => b.para.line_spacing = (n as f32 / 2.4).round() / 100.,
            (n, _) => b.para.absolute_line_spacing = Some(if n < 0 { AbsoluteLineSpacing::Exact(-n) } else { AbsoluteLineSpacing::AtLeast(n) }),
        }
        self.blocks.push(b);
    }

    fn flush_table(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let rows = std::mem::take(&mut self.rows);
        let lines = |t: &RichText| {
            let mut at = 0;
            t.text.split('\n').map(|l| { let b = Block::new(BlockKind::Text, t.slice(at..at + l.len())); at += l.len() + 1; b }).collect()
        };
        self.blocks.push(crate::legacy::cells_table_block(rows.iter().map(|r| r.iter().map(lines).collect()).collect()));
        self.in_table = false;
    }

    fn run(&mut self) {
        let mut stack: Vec<State> = vec![];
        let mut st = State { uc: 1, size: 24, ..Default::default() };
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
                        (st.skip, st.fonts) = (true, false);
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
        let px = |twips: Option<i32>| crate::page::twips_to_px(twips.unwrap_or(0));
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
            "colortbl" => {
                self.read_colors();
                st.skip = true;
            }
            "fonttbl" => (st.skip, st.fonts) = (true, true),
            "f" if st.fonts => self.fonts.push((param.unwrap_or(0), String::new())),
            "falt" | "panose" | "fname" => st.fonts = false,
            "f" => st.marks.font = self.fonts.iter().find(|(n, _)| Some(*n) == param).map(|(_, f)| f.trim().trim_end_matches(';').trim().to_string()).filter(|f| !f.is_empty()),
            "cf" => st.marks.color_hex = self.color(param).filter(|c| *c != 0),
            "highlight" | "cb" | "chcbpat" => st.marks.bg_color = self.color(param).and_then(crate::paste::highlight),
            "super" => st.marks.vert = on.then_some(Vert::Superscript),
            "sub" => st.marks.vert = on.then_some(Vert::Subscript),
            "nosupersub" => st.marks.vert = None,
            "li" | "lin" => self.set.indent_left = px(param),
            "ri" | "rin" => self.set.indent_right = px(param),
            "fi" => self.set.indent_first = px(param),
            "sb" => self.set.space_before = px(param),
            "sa" => self.set.space_after = px(param),
            "sl" => self.line = (param.unwrap_or(0), false),
            "slmult" => self.line.1 = param == Some(1),
            "stylesheet" | "info" | "pict" | "header" | "footer" | "headerl" | "headerr" | "footerl" | "footerr" | "fldinst" | "themedata" | "colorschememapping" | "latentstyles" | "datastore" | "xmlnstbl" | "listtable" | "listoverridetable" | "rsidtbl" | "generator" | "pgdsctbl" | "object" | "shp" | "nonshppict" => st.skip = true,
            "par" | "sect" => self.end_para(),
            "line" => self.text("\n", st),
            "tab" => self.text("\t", st),
            "page" => self.end_para(),
            "pard" => {
                (self.align, self.set, self.line, self.outline) = (Align::Left, Paragraph::default(), (0, false), None);
            }
            "plain" => (st.marks, st.size) = (Marks::default(), 24),
            "b" => st.marks.bold = on,
            "i" => st.marks.italic = on,
            "ul" | "uld" | "uldb" | "ulw" => st.marks.underline = on,
            "ulnone" => st.marks.underline = false,
            "strike" | "striked" => st.marks.strike = on,
            "fs" => st.size = param.filter(|p| *p > 0).unwrap_or(24),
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
                let t = std::mem::take(&mut self.para);
                self.cells.push(t.slice(0..t.text.trim_end_matches('\n').len()));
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

/// The fonts and colours used, numbered from 1.
#[derive(Default)]
struct Tables {
    fonts: Vec<String>,
    colors: Vec<u32>,
}

fn index<T: PartialEq>(list: &mut Vec<T>, v: T) -> usize {
    list.iter().position(|x| *x == v).unwrap_or_else(|| { list.push(v); list.len() - 1 }) + 1
}

/// `heading`: its size; it is bold where nothing says otherwise.
fn runs(t: &RichText, heading: Option<f32>, tables: &mut Tables, out: &mut String) {
    let hex = |c: crate::palette::Rgba| {
        let on = |v: u8| (v as f32 * c.a + 255. * (1. - c.a)).round() as u32;
        on(c.r) << 16 | on(c.g) << 8 | on(c.b)
    };
    for (range, m) in t.spans() {
        out.push_str("{\\plain");
        if let Some(f) = &m.font { out.push_str(&format!("\\f{}", index(&mut tables.fonts, f.clone()))); }
        if let Some(c) = m.color_hex.or_else(|| m.text_color.as_ref().and_then(|c| crate::palette::text_color(&c.0)).map(hex)) { out.push_str(&format!("\\cf{}", index(&mut tables.colors, c & 0xFF_FFFF))); }
        if let Some(c) = m.bg_color.as_ref().and_then(|c| crate::palette::bg_color(&c.0)).map(hex) {
            let n = index(&mut tables.colors, c);
            out.push_str(&format!("\\chshdng0\\chcbpat{n}\\cb{n}"));
        }
        match m.vert { Some(Vert::Superscript) => out.push_str("\\super"), Some(Vert::Subscript) => out.push_str("\\sub"), None => {} }
        if m.bold || heading.is_some() && !m.regular() {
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
        out.push_str(&format!("\\fs{}", m.size.or(heading).map_or(BODY, |s| (s * 2.).round() as i32)));
        out.push(' ');
        esc(&t.text[range], out);
        out.push('}');
    }
}

fn blocks(bs: &[Block], tables: &mut Tables, out: &mut String) {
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
                        for (i, b) in cell.blocks.iter().enumerate() {
                            if i > 0 { out.push_str("\\par "); }
                            runs(&b.text, None, tables, out);
                        }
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
        let p = &b.para;
        for (word, px) in [("li", p.indent_left), ("ri", p.indent_right), ("fi", p.indent_first), ("sb", p.space_before), ("sa", p.space_after)] {
            if px != 0. { out.push_str(&format!("\\{word}{}", crate::page::px_to_twips(px))); }
        }
        match p.absolute_line_spacing {
            Some(AbsoluteLineSpacing::Exact(t)) => out.push_str(&format!("\\sl-{t}\\slmult0")),
            Some(AbsoluteLineSpacing::AtLeast(t)) => out.push_str(&format!("\\sl{t}\\slmult0")),
            None if p.line_spacing > 0. => out.push_str(&format!("\\sl{}\\slmult1", (p.line_spacing * 240.).round() as i32)),
            None => {}
        }
        let size = match &b.kind {
            BlockKind::Heading { level, .. } => {
                out.push_str(&format!("\\outlinelevel{}\\b", level.saturating_sub(1)));
                Some(HEADINGS[(*level as usize).clamp(1, 6) - 1])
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
        runs(&b.text, size, tables, out);
        out.push_str("\\b0\\par\n");
        if !b.children.is_empty() {
            blocks(&b.children, tables, out);
        }
    }
}

pub fn export(doc: &Document) -> String {
    let (mut body, mut tables) = (String::new(), Tables::default());
    blocks(&doc.blocks, &mut tables, &mut body);
    let mut out = String::from("{\\rtf1\\ansi\\ansicpg936\\deff0\\uc1{\\fonttbl{\\f0\\fnil\\fcharset134 SimSun;}");
    for (i, f) in tables.fonts.iter().enumerate() {
        // In the code page above.
        let name: String = encoding_rs::GBK.encode(&f.replace(['\\', '{', '}', ';'], "")).0.iter().map(|b| if b.is_ascii() { (*b as char).to_string() } else { format!("\\'{b:02x}") }).collect();
        out.push_str(&format!("{{\\f{}\\fnil\\fcharset134 {name};}}", i + 1));
    }
    out.push('}');
    if !tables.colors.is_empty() {
        out.push_str("{\\colortbl;");
        for c in &tables.colors { out.push_str(&format!("\\red{}\\green{}\\blue{};", c >> 16, c >> 8 & 255, c & 255)); }
        out.push('}');
    }
    out.push_str(&format!("\\f0\\fs{BODY}\n"));
    let title = doc.title.text.trim();
    if !title.is_empty() {
        out.push_str("\\pard\\qc\\outlinelevel0\\b\\fs44 ");
        esc(title, &mut out);
        out.push_str("\\b0\\fs21\\par\n");
    }
    out.push_str(&body);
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

    #[test]
    fn fonts_colours_and_spacing_round_trip() {
        let mut t = RichText::default();
        t.push("默认 ", Marks::default());
        t.push("字体", Marks { font: Some("黑体".into()), size: Some(12.), color_hex: Some(0xC00000), ..Default::default() });
        t.push("x", Marks { font: Some("Times New Roman".into()), vert: Some(Vert::Superscript), bg_color: Some(ColorName("yellow".into())), ..Default::default() });
        t.push("y", Marks { vert: Some(Vert::Subscript), color_hex: Some(0x0070C0), ..Default::default() });
        let mut p = Block::new(BlockKind::Text, t.clone());
        p.para = Paragraph { indent_first: 28., indent_left: 20., indent_right: 10., line_spacing: 1.75, space_before: 6., space_after: 8., ..Default::default() };
        let mut q = Block::text("固定");
        q.para.absolute_line_spacing = Some(AbsoluteLineSpacing::Exact(400));
        let mut h = RichText::plain("标题");
        h.push("细", Marks::default());
        h.update_marks("标题".len().."标题细".len(), |m| m.set_regular(true));
        let mut cells = crate::legacy::table_block(vec![vec!["a".into(), "b\nc".into()]]);
        if let BlockKind::Table(table) = &mut cells.kind { table.rows[0][0].blocks[0].text = t; }
        let blocks = vec![p, q, Block::new(BlockKind::Heading { level: 1, seq_auto: false }, h), cells, Block::text("后")];
        let xml = |b: &[Block]| crate::docxml::serialize(&Document { blocks: b.to_vec(), ..Default::default() });
        let doc = Document { blocks, ..Default::default() };
        assert_eq!(xml(&import(export(&doc).as_bytes()).blocks), xml(&doc.blocks), "{}", export(&doc));
    }

    #[test]
    fn reads_what_textedit_copies() {
        let d = import(br"{\rtf1\ansi\ansicpg936\cocoartf2761
\cocoatextscaling0\cocoaplatform0{\fonttbl\f0\fswiss\fcharset0 Helvetica-Bold;\f1\fnil\fcharset134 PingFangSC-Regular;{\f2\fnil Menlo{\*\falt Monaco};}}
{\colortbl;\red255\green255\blue255;\red192\green0\blue0;}
{\*\expandedcolortbl;;\cssrgb\c80000\c0\c0;}
\pard\tx560\pardirnatural\qc\partightenfactor0

\f0\b\fs36 \cf2 Hi
\f1\b0 \'d6\'d0\f2\fs24\cf0 z\
}");
        let t = &d.blocks[0].text;
        let runs: Vec<_> = t.spans().map(|(r, m)| (&t.text[r], m.font.as_deref().unwrap(), m.size.unwrap(), m.bold, m.color_hex)).collect();
        assert_eq!(runs, [("Hi", "Helvetica-Bold", 18., true, Some(0xC00000)), ("中", "PingFangSC-Regular", 18., false, Some(0xC00000)), ("z", "Menlo", 12., false, None)]);
        assert_eq!((d.blocks[0].align, d.blocks.len()), (Align::Center, 1));
    }
}
