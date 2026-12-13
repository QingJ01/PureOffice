//! Rich Text Format: reading into blocks and writing a document out.
//! Covers what Word, WPS and TextEdit put in ordinary documents: paragraphs,
//! alignment, outline levels (headings), bold / italic / underline / strike,
//! font size, line breaks, tables (as rows of cells), Unicode (`\uN`) and
//! code-page text (`\'hh`, GBK under `\ansicpg936`). Pictures and fields
//! keep their visible result only.

use crate::model::*;
use std::collections::HashMap;

#[derive(Clone, Default)]
struct State {
    marks: Marks,
    /// Skip text (font table, stylesheet, info, `\*` destinations…).
    skip: bool,
    uc: usize,
}

#[derive(Clone, Copy, Default)]
struct StyleDef {
    outline: Option<u8>,
    para: Paragraph,
    line_twips: Option<i32>,
    line_multiple: bool,
    align: Align,
}

fn control_at(src: &[u8], mut pos: usize) -> Option<(String, Option<i32>, usize)> {
    if src.get(pos) != Some(&b'\\') { return None; }
    pos += 1;
    let start = pos;
    while pos < src.len() && src[pos].is_ascii_alphabetic() { pos += 1; }
    if pos == start { return None; }
    let word = String::from_utf8_lossy(&src[start..pos]).into_owned();
    let pstart = pos;
    if pos < src.len() && (src[pos] == b'-' || src[pos].is_ascii_digit()) {
        pos += 1;
        while pos < src.len() && src[pos].is_ascii_digit() { pos += 1; }
    }
    let param = std::str::from_utf8(&src[pstart..pos]).ok().and_then(|p| p.parse().ok());
    if src.get(pos) == Some(&b' ') { pos += 1; }
    Some((word, param, pos))
}

/// Read the stylesheet with a small control-word scanner. The main reader
/// treats it as a skipped destination, but paragraph styles carry the outline
/// level and spacing that numbered Word forms rely on.
fn stylesheet(src: &[u8]) -> HashMap<u8, StyleDef> {
    let mut out = HashMap::new();
    let Some(mut pos) = src.windows(12).position(|w| w == b"{\\stylesheet") else { return out };
    pos += 12;
    while pos < src.len() {
        while pos < src.len() && src[pos].is_ascii_whitespace() { pos += 1; }
        if src.get(pos) == Some(&b'}') { break; }
        if src.get(pos) != Some(&b'{') { pos += 1; continue; }
        let start = pos + 1;
        let mut end = start;
        let mut depth = 1usize;
        while end < src.len() && depth > 0 {
            match src[end] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            end += 1;
        }
        let entry = &src[start..end.saturating_sub(1)];
        let mut at = 0usize;
        while at < entry.len() && entry[at].is_ascii_whitespace() { at += 1; }
        if entry.get(at) == Some(&b'*') { at += 1; }
        let Some((word, id, mut cursor)) = control_at(entry, at) else { pos = end; continue };
        if word != "s" {
            pos = end;
            continue;
        }
        let Some(id) = id.filter(|id| (0..=255).contains(id)).map(|id| id as u8) else { pos = end; continue };
        let mut def = StyleDef::default();
        while cursor < entry.len() {
            if entry[cursor] == b'\\'
                && let Some((word, param, next)) = control_at(entry, cursor)
            {
                match word.as_str() {
                    "outlinelevel" => def.outline = param.map(|p| p.clamp(0, 8) as u8),
                    "sb" => def.para.space_before = crate::page::twips_to_px(param.unwrap_or(0)),
                    "sa" => def.para.space_after = crate::page::twips_to_px(param.unwrap_or(0)),
                    "li" => def.para.indent_left = crate::page::twips_to_px(param.unwrap_or(0)),
                    "ri" => def.para.indent_right = crate::page::twips_to_px(param.unwrap_or(0)),
                    "fi" => def.para.indent_first = crate::page::twips_to_px(param.unwrap_or(0)),
                    "sl" => def.line_twips = param,
                    "slmult" => def.line_multiple = param != Some(0),
                    "qc" => def.align = Align::Center,
                    "qr" => def.align = Align::Right,
                    "qj" => def.align = Align::Justify,
                    "ql" => def.align = Align::Left,
                    _ => {}
                }
                cursor = next;
            } else {
                cursor += 1;
            }
        }
        out.insert(id, def);
        pos = end;
    }
    out
}

struct Reader<'a> {
    src: &'a [u8],
    pos: usize,
    codepage: &'static encoding_rs::Encoding,
    blocks: Vec<Block>,
    para: RichText,
    align: Align,
    outline: Option<u8>,
    para_props: Paragraph,
    /// `\sl` + `\slmult` are order-independent in Word files.
    line_twips: Option<i32>,
    line_multiple: bool,
    /// Current `\listtext` label being captured.
    list_label: String,
    list_capture: Option<usize>,
    depth: usize,
    /// Bytes from `\'hh` waiting to be decoded together (multi-byte code pages).
    pending: Vec<u8>,
    /// The current table row's finished cells, and the rows so far.
    cells: Vec<String>,
    rows: Vec<Vec<String>>,
    row_edges: Vec<i32>,
    row_left: i32,
    row_widths: Vec<Vec<i32>>,
    in_table: bool,
    styles: HashMap<u8, StyleDef>,
    style: Option<u8>,
}

pub fn import(bytes: &[u8]) -> Document {
    let mut r = Reader { src: bytes, pos: 0, codepage: encoding_rs::WINDOWS_1252, blocks: vec![], para: RichText::default(), align: Align::Left, outline: None, para_props: Paragraph::default(), line_twips: None, line_multiple: false, list_label: String::new(), list_capture: None, depth: 0, pending: vec![], cells: vec![], rows: vec![], row_edges: vec![], row_left: 0, row_widths: vec![], in_table: false, styles: stylesheet(bytes), style: None };
    r.run();
    if !r.para.text.is_empty() || !r.list_label.is_empty() {
        r.end_para();
    }
    r.flush_table();
    if r.blocks.is_empty() {
        r.blocks.push(Block::text(""));
    }
    Document { blocks: r.blocks, ..Default::default() }
}

/// Turn per-row `\cellx` right edges into the table grid. Word writes one
/// logical cell per span, so rows with merged cells have fewer edges; the union
/// of all right edges is the physical grid and each edge pair gives a colspan.
fn apply_cellx_grid(table: &mut crate::model::Table, row_widths: &[Vec<i32>], cell_counts: &[usize]) {
    if row_widths.len() != cell_counts.len() || table.rows.len() != cell_counts.len() {
        return;
    }
    if row_widths.iter().zip(cell_counts).any(|(edges, count)| edges.len() != *count) {
        return;
    }
    let edge_widths = |edges: &[i32]| {
        let mut prev = 0;
        edges.iter().map(|edge| {
            let width = crate::page::twips_to_px((edge - prev).max(1));
            prev = *edge;
            width
        }).collect::<Vec<_>>()
    };
    let varied = cell_counts.iter().any(|count| *count != cell_counts[0]);
    if !varied {
        if let Some(edges) = row_widths.iter().find(|edges| edges.len() == table.ncols()) {
            table.col_widths = edge_widths(edges);
        }
        return;
    }
    let mut grid: Vec<i32> = row_widths.iter().flatten().copied().collect();
    grid.sort_unstable();
    grid.dedup();
    if grid.len() < 2 || grid.iter().any(|edge| *edge <= 0) || row_widths.iter().any(|edges| edges.windows(2).any(|w| w[0] >= w[1])) {
        return;
    }
    let source_rows = table.rows.clone();
    let mut merged_rows = vec![];
    for (r, edges) in row_widths.iter().enumerate() {
        let mut row = vec![crate::model::TableCell::empty(); grid.len()];
        let mut owned = vec![false; grid.len()];
        let mut prev = 0;
        let mut valid = true;
        for (c, edge) in edges.iter().enumerate() {
            let boundary = |x| if x == 0 { Some(0) } else { grid.iter().position(|edge| *edge == x).map(|ix| ix + 1) };
            let (Some(start), Some(end)) = (boundary(prev), boundary(*edge)) else { valid = false; break };
            if end <= start || c >= source_rows[r].len() {
                valid = false;
                break;
            }
            let mut cell = source_rows[r][c].clone();
            cell.colspan = (end - start) as u32;
            row[start] = cell;
            owned[start] = true;
            for slot in start + 1..end {
                row[slot] = crate::model::TableCell::covered();
                owned[slot] = true;
            }
            prev = *edge;
        }
        if !valid || owned.iter().any(|owned| !owned) {
            return;
        }
        merged_rows.push(row);
    }
    table.rows = merged_rows;
    table.col_widths = edge_widths(&grid);
}

impl Reader<'_> {
    fn flush_bytes(&mut self, st: &State) {
        if self.pending.is_empty() {
            return;
        }
        let (t, _, _) = self.codepage.decode(&self.pending);
        let t = t.into_owned();
        self.pending.clear();
        if self.list_capture.is_some() {
            self.list_label.push_str(&t);
        } else if !st.skip {
            self.para.push(&t, st.marks.clone());
        }
    }

    fn text(&mut self, s: &str, st: &State) {
        self.flush_bytes(st);
        if self.list_capture.is_some() {
            self.list_label.push_str(s);
        } else if !st.skip && !s.is_empty() {
            self.para.push(s, st.marks.clone());
        }
    }

    fn end_para(&mut self) {
        // \par inside a table cell is a line break within the cell.
        if self.in_table {
            self.para.push("\n", Marks::default());
            return;
        }
        let mut text = std::mem::take(&mut self.para);
        let label = std::mem::take(&mut self.list_label);
        let numbered = label.trim_end().chars().next().is_some_and(|c| c.is_ascii_digit());
        let label_depth = label.trim().split('.').filter(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())).count();
        let style = self.style.and_then(|id| self.styles.get(&id));
        let outline = self.outline.or_else(|| style.and_then(|s| s.outline));
        // Word forms often omit outlinelevel on their custom heading styles.
        // Their numbered headings are bold, unlike ordinary numbered list items.
        let body_bold = !text.text.is_empty() && text.spans().all(|(range, marks)| marks.bold || text.text[range].trim().is_empty());
        let auto_heading = numbered && (outline.is_some() || body_bold);
        if !auto_heading && !label.is_empty() {
            let mut with_label = RichText::plain(label);
            with_label.append(&text);
            text = with_label;
        }
        let kind = if auto_heading || outline.is_some() {
            let base = outline.unwrap_or(0) + 1;
            let level = if auto_heading && label_depth > 1 { label_depth } else { base as usize }.clamp(1, 9);
            BlockKind::Heading { level: level as u8, seq_auto: auto_heading }
        } else {
            BlockKind::Text
        };
        let mut b = Block::new(kind, text);
        b.align = self.align;
        let mut para = self.para_props;
        if let Some(twips) = self.line_twips {
            if self.line_multiple {
                para.line_spacing = (twips as f32 / 240.).max(0.);
            } else if twips < 0 {
                para.absolute_line_spacing = Some(crate::model::AbsoluteLineSpacing::AtLeast(twips.saturating_abs()));
            } else if twips > 0 {
                para.absolute_line_spacing = Some(crate::model::AbsoluteLineSpacing::Exact(twips));
            }
        }
        b.para = para;
        self.blocks.push(b);
    }

    fn flush_table(&mut self) {
        if self.rows.is_empty() {
            self.row_widths.clear();
            return;
        }
        let rows = std::mem::take(&mut self.rows);
        let cell_counts: Vec<usize> = rows.iter().map(|row| row.len()).collect();
        let mut block = crate::legacy::table_block(rows);
        let widths = std::mem::take(&mut self.row_widths);
        if let BlockKind::Table(table) = &mut block.kind {
            apply_cellx_grid(table, &widths, &cell_counts);
            table.repair();
        }
        self.blocks.push(block);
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
                    self.depth += 1;
                    // `{\*\dest …}`: an ignorable destination.
                    if self.src[self.pos..].starts_with(b"\\*") {
                        st.skip = true;
                    }
                }
                b'}' => {
                    self.flush_bytes(&st);
                    if self.list_capture == Some(self.depth) {
                        self.list_capture = None;
                    }
                    self.depth = self.depth.saturating_sub(1);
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
        let list_text_control = self.list_capture.is_some() && matches!(word, "tab" | "line" | "u" | "emdash" | "endash" | "bullet" | "lquote" | "rquote" | "ldblquote" | "rdblquote");
        if st.skip && word != "listtext" && !list_text_control {
            return;
        }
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
            "listtext" => {
                st.skip = true;
                self.list_capture = Some(self.depth);
                self.list_label.clear();
            }
            "par" | "sect" => self.end_para(),
            "line" => self.text("\n", st),
            "tab" => self.text("\t", st),
            "page" => self.end_para(),
            "pard" => {
                self.align = Align::Left;
                self.outline = None;
                self.para_props = Paragraph::default();
                self.line_twips = None;
                self.line_multiple = false;
                self.style = None;
            }
            "s" => {
                self.style = param.and_then(|id| u8::try_from(id).ok());
                if let Some(def) = self.style.and_then(|id| self.styles.get(&id)).copied() {
                    self.align = def.align;
                    self.outline = def.outline;
                    self.para_props = def.para;
                    self.line_twips = def.line_twips;
                    self.line_multiple = def.line_multiple;
                }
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
            "sb" => self.para_props.space_before = crate::page::twips_to_px(param.unwrap_or(0).max(0)),
            "sa" => self.para_props.space_after = crate::page::twips_to_px(param.unwrap_or(0).max(0)),
            "li" => self.para_props.indent_left = crate::page::twips_to_px(param.unwrap_or(0)),
            "ri" => self.para_props.indent_right = crate::page::twips_to_px(param.unwrap_or(0)),
            "fi" => self.para_props.indent_first = crate::page::twips_to_px(param.unwrap_or(0)),
            "sl" => self.line_twips = param,
            "slmult" => self.line_multiple = param != Some(0),
            "trleft" => self.row_left = param.unwrap_or(0),
            "cellx" => {
                if let Some(x) = param {
                    self.row_edges.push(x - self.row_left);
                }
            }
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
                let mut t = std::mem::take(&mut self.para).text;
                let label = std::mem::take(&mut self.list_label);
                if !label.is_empty() {
                    t.insert_str(0, &label);
                }
                self.cells.push(t.trim_end_matches('\n').to_string());
            }
            "row" => {
                let row = std::mem::take(&mut self.cells);
                if !row.is_empty() {
                    self.rows.push(row);
                    self.row_widths.push(std::mem::take(&mut self.row_edges));
                }
            }
            "trowd" => {
                self.in_table = true;
                self.row_edges.clear();
                self.row_left = 0;
            }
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
    fn numbered_outline_labels_become_auto_headings_with_paragraph_format() {
        let rtf = br"{\rtf1\ansi\deff0
{\listtext\pard\plain 1\tab}\pard\plain\ql\fi-432\li432\sl360\slmult1\outlinelevel0\ls2\ilvl0\b General information\par
{\listtext\pard\plain 1.1\tab}\pard\plain\ql\fi-578\li578\sb120\sa240\sl-300\slmult0\outlinelevel1\ls2\ilvl1\b Details\par
\pard Normal\par}";
        let doc = import(rtf);
        assert_eq!(doc.blocks.len(), 3);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Heading { level: 1, seq_auto: true }));
        assert_eq!(doc.blocks[0].text.text, "General information");
        assert_eq!(doc.blocks[0].para.indent_left, 28.8);
        assert_eq!(doc.blocks[0].para.indent_first, -28.8);
        assert_eq!(doc.blocks[0].para.line_spacing, 1.5);
        assert!(matches!(doc.blocks[1].kind, BlockKind::Heading { level: 2, seq_auto: true }));
        assert_eq!(doc.blocks[1].text.text, "Details");
        assert_eq!(doc.blocks[1].para.space_before, 8.);
        assert_eq!(doc.blocks[1].para.space_after, 16.);
        assert_eq!(doc.blocks[1].para.absolute_line_spacing, Some(crate::model::AbsoluteLineSpacing::AtLeast(300)));
        assert!(matches!(doc.blocks[2].kind, BlockKind::Text));
    }

    #[test]
    fn unbold_numbered_list_items_stay_text() {
        let rtf = br"{\rtf1\ansi\deff0{\listtext\pard\plain 1\tab}\pard\plain\ql\fi-360\li360\ls2\ilvl0 First item\par}";
        let doc = import(rtf);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Text));
        assert_eq!(doc.blocks[0].text.text, "1\tFirst item");
    }

    #[test]
    fn stylesheet_styles_apply_to_numbered_headings_and_body_text() {
        let rtf = br"{\rtf1\ansi\deff0{\stylesheet{\s29\ql\fi-432\li432\sb120\sa240\sl360\slmult1 Vordrucktext;}{\s30\qr\outlinelevel2 Rubrik;}}
{\listtext\pard\plain 3.1\tab}\pard\plain\s29\ls2\ilvl1\b Numbered details\par
\pard\plain\s29 Body copy\par
{\listtext\pard\plain 4\tab}\pard\plain\s30\ls3\ilvl0\b Right aligned\par}";
        let doc = import(rtf);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Heading { level: 2, seq_auto: true }));
        assert_eq!(doc.blocks[0].para.indent_left, 28.8);
        assert_eq!(doc.blocks[0].para.indent_first, -28.8);
        assert_eq!(doc.blocks[0].para.space_before, 8.);
        assert_eq!(doc.blocks[0].para.space_after, 16.);
        assert_eq!(doc.blocks[0].para.line_spacing, 1.5);
        assert!(matches!(doc.blocks[1].kind, BlockKind::Text));
        assert_eq!(doc.blocks[1].para, doc.blocks[0].para);
        assert!(matches!(doc.blocks[2].kind, BlockKind::Heading { level: 3, seq_auto: true }));
        assert_eq!(doc.blocks[2].align, Align::Right);
    }

    #[test]
    fn table_cellx_edges_keep_relative_column_widths() {
        let rtf = br"{\rtf1\ansi\deff0\trowd\cellx1000\cellx3000\pard\intbl wide\cell wider\cell\row\pard after\par}";
        let doc = import(rtf);
        let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!("{:?}", doc.blocks[0].kind) };
        assert_eq!(table.col_widths, vec![crate::page::twips_to_px(1000), crate::page::twips_to_px(2000)]);
        assert_eq!(doc.blocks[1].text.text, "after");
    }

    #[test]
    fn varying_cellx_rows_rebuild_horizontal_spans() {
        let rtf = br"{\rtf1\ansi\deff0
\trowd\trleft0\cellx2000\cellx3000\pard\intbl head\cell year\cell\row
\trowd\trleft0\cellx1000\cellx2000\cellx3000\pard\intbl n\cell name\cell amount\cell\row
\pard after\par}";
        let doc = import(rtf);
        let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!("{:?}", doc.blocks[0].kind) };
        assert_eq!(table.ncols(), 3);
        assert_eq!(table.rows[0][0].colspan, 2);
        assert!(table.rows[0][1].is_covered());
        assert_eq!(table.rows[0][2].blocks[0].text.text, "year");
        assert_eq!(table.rows[1][1].blocks[0].text.text, "name");
        assert_eq!(table.col_widths, vec![crate::page::twips_to_px(1000); 3]);

        let out = crate::docx::export(&doc, &crate::docx::Options::default());
        let back = crate::docx::import(&out.bytes, &crate::docx::ImportOptions::default()).unwrap().doc;
        let BlockKind::Table(back) = &back.blocks[0].kind else { panic!("{:?}", back.blocks[0].kind) };
        assert_eq!(back.rows[0][0].colspan, 2);
        assert!(back.rows[0][1].is_covered());
        assert_eq!(back.rows[0][2].blocks[0].text.text, "year");
    }

    #[test]
    fn numbered_rtf_headings_survive_docx_round_trip() {
        let rtf = br"{\rtf1\ansi\deff0
{\listtext\pard\plain 1\tab}\pard\plain\ql\fi-432\li432\sl360\slmult1\outlinelevel0\ls2\ilvl0\b General information\par
{\listtext\pard\plain 1.1\tab}\pard\plain\ql\fi-578\li578\sl360\slmult1\outlinelevel1\ls2\ilvl1\b Details\par}";
        let doc = import(rtf);
        let out = crate::docx::export(&doc, &crate::docx::Options::default());
        let back = crate::docx::import(&out.bytes, &crate::docx::ImportOptions::default()).unwrap().doc;
        for (before, after) in doc.blocks.iter().zip(&back.blocks) {
            assert_eq!(before.kind, after.kind);
            assert_eq!(before.text.text, after.text.text);
            assert_eq!(before.para, after.para);
        }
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
