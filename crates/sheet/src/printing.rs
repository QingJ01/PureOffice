//! 页面布局: 打印区域 and 打印标题 are the `_xlnm.Print_Area` /
//! `_xlnm.Print_Titles` defined names in IronCalc's model (so XLS export and
//! formulas see them); 页眉页脚 and manual 分页符 are sheet XML
//! (`headerFooter`, `rowBreaks`, `colBreaks`) kept in [`SheetExt`]. The
//! pagination here is shared by PDF export, 打印预览 and 分页预览.

use crate::{Workbook, calc, column_name};
use pureoffice_opc::Package;
use pureoffice_opc::xml::{esc, parse};

/// (first row, first column, last row, last column), 1-based inclusive.
pub type Rect = (i32, i32, i32, i32);
const ROWS: i32 = 1_048_576;
const COLS: i32 = 16_384;

/// 页眉 / 页脚: left, centre and right sections in the file's `&` codes
/// (`&P` page, `&N` pages, `&D` date, `&T` time, `&F` file, `&A` sheet).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeaderFooter {
    pub header: [String; 3],
    pub footer: [String; 3],
    /// The element's attributes and its first-page / even-page children,
    /// carried verbatim when the odd header/footer are rewritten.
    pub(crate) attrs: String,
    pub(crate) extra: String,
    /// What the first page / even pages print instead (header, footer), when
    /// the file sets them apart (`differentFirst`, `differentOddEven`); one
    /// it leaves out is blank there.
    pub first: Option<Sections>,
    pub even: Option<Sections>,
}

/// The three sections of a header and of a footer.
pub type Sections = ([String; 3], [String; 3]);

impl HeaderFooter {
    /// The header and footer of the sheet's `page`th page (from 1).
    pub fn on_page(&self, page: usize) -> (&[String; 3], &[String; 3]) {
        let own = match page { 1 if self.first.is_some() => &self.first, p if p % 2 == 0 => &self.even, _ => &None };
        own.as_ref().map_or((&self.header, &self.footer), |(h, f)| (h, f))
    }

    pub fn is_empty(&self) -> bool { self.header.iter().chain(&self.footer).all(|s| s.is_empty()) && self.extra.is_empty() }
}

/// `&L…&C…&R…` → the three sections (text before any code is centred).
pub fn split_sections(s: &str) -> [String; 3] {
    let mut out: [String; 3] = Default::default();
    let mut cur = 1;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '&' {
            match it.peek() {
                Some('L') => { it.next(); cur = 0; continue }
                Some('C') => { it.next(); cur = 1; continue }
                Some('R') => { it.next(); cur = 2; continue }
                Some('&') => { it.next(); out[cur].push_str("&&"); continue }
                _ => {}
            }
        }
        out[cur].push(c);
    }
    out
}

pub fn join_sections(s: &[String; 3]) -> String {
    ["&L", "&C", "&R"].iter().zip(s).filter(|(_, t)| !t.is_empty()).map(|(k, t)| format!("{k}{t}")).collect()
}

/// What `&` codes stand for on one printed page.
pub struct HfContext<'a> { pub page: usize, pub pages: usize, pub sheet: &'a str, pub file: &'a str, pub date: &'a str, pub time: &'a str }

/// A section as printed: codes substituted, font/size/colour codes dropped.
pub fn render_section(s: &str, cx: &HfContext) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '&' || i + 1 >= chars.len() { out.push(chars[i]); i += 1; continue }
        let c = chars[i + 1];
        i += 2;
        match c {
            'P' => out += &cx.page.to_string(),
            'N' => out += &cx.pages.to_string(),
            'D' => out += cx.date,
            'T' => out += cx.time,
            'F' => out += cx.file,
            'A' => out += cx.sheet,
            '&' => out.push('&'),
            // &"Font,Style"
            '"' => { while i < chars.len() && chars[i] != '"' { i += 1 } i += 1; }
            // &K + six hex digits (or a theme colour).
            'K' => i = (i + 6).min(chars.len()),
            d if d.is_ascii_digit() => { while i < chars.len() && chars[i].is_ascii_digit() { i += 1 } }
            _ => {}
        }
    }
    out
}

/// Today's date and time in the workbook time zone (UTC+8), as
/// `yyyy/m/d` and `h:mm` for `&D` / `&T`.
pub fn now_strings() -> (String, String) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) + 8 * 3600;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468; let era = z.div_euclid(146_097); let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (format!("{y}/{m}/{d}"), format!("{}:{:02}", rem / 3600, rem % 3600 / 60))
}

fn quote(name: &str) -> String {
    if name.chars().all(|c| c.is_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit()) { name.to_string() } else { format!("'{}'", name.replace('\'', "''")) }
}

/// A rectangle as an absolute reference: whole rows `$1:$2`, whole columns
/// `$A:$B`, otherwise `$A$1:$D$5`.
pub fn abs_ref(sheet: &str, (r1, c1, r2, c2): Rect) -> String {
    let body = if c1 == 1 && c2 == COLS { format!("${r1}:${r2}") }
        else if r1 == 1 && r2 == ROWS { format!("${}:${}", column_name(c1), column_name(c2)) }
        else if (r1, c1) == (r2, c2) { format!("${}${r1}", column_name(c1)) }
        else { format!("${}${r1}:${}${r2}", column_name(c1), column_name(c2)) };
    format!("{}!{body}", quote(sheet))
}

fn parse_col(s: &str) -> Option<i32> {
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_alphabetic()) { return None }
    let n = s.to_ascii_uppercase().chars().try_fold(0i32, |n, c| n.checked_mul(26)?.checked_add(c as i32 - 'A' as i32 + 1))?;
    (1..=COLS).contains(&n).then_some(n)
}

/// One cell, `A1:B2`, `1:2` or `A:B` reference (with or without `$` and a
/// sheet prefix) as a rectangle.
pub fn parse_ref(s: &str) -> Option<Rect> {
    let s = s.trim();
    let body = match s.rfind('!') { Some(i) => &s[i + 1..], None => s };
    let body = body.replace('$', "");
    let (a, b) = body.split_once(':').unwrap_or((&body, &body));
    let split = |t: &str| { let i = t.find(|c: char| c.is_ascii_digit()).unwrap_or(t.len()); (t[..i].to_string(), t[i..].to_string()) };
    let ((ca, ra), (cb, rb)) = (split(a), split(b));
    let row = |t: &str| t.parse::<i32>().ok().filter(|r| (1..=ROWS).contains(r));
    let rect = match (ca.is_empty(), ra.is_empty(), cb.is_empty(), rb.is_empty()) {
        (true, false, true, false) => (row(&ra)?, 1, row(&rb)?, COLS),
        (false, true, false, true) => (1, parse_col(&ca)?, ROWS, parse_col(&cb)?),
        (false, false, false, false) => (row(&ra)?, parse_col(&ca)?, row(&rb)?, parse_col(&cb)?),
        _ => return None,
    };
    Some((rect.0.min(rect.2), rect.1.min(rect.3), rect.0.max(rect.2), rect.1.max(rect.3)))
}

/// The references in a comma union, unreadable ones left out.
pub fn parse_union(s: &str) -> Vec<Rect> { union_parts(s).iter().filter_map(|p| parse_ref(p)).collect() }

/// A comma union as typed: `None` when any part isn't a reference.
pub fn parse_areas(s: &str) -> Option<Vec<Rect>> { union_parts(s).iter().map(|p| parse_ref(p)).collect() }

/// The parts of a comma union (commas inside quoted sheet names kept).
fn union_parts(s: &str) -> Vec<String> {
    let s = s.trim().trim_start_matches('=');
    let (mut parts, mut cur, mut quoted) = (vec![], String::new(), false);
    for c in s.chars() {
        if c == '\'' { quoted = !quoted }
        if c == ',' && !quoted { parts.push(std::mem::take(&mut cur)) } else { cur.push(c) }
    }
    parts.push(cur);
    parts
}

/// Manual 分页符: the first row (column) of each new page, ascending.
fn breaks_xml(tag: &str, list: &[i32], max: i32) -> Option<String> {
    (!list.is_empty()).then(|| format!("<{tag} count=\"{n}\" manualBreakCount=\"{n}\">{}</{tag}>", list.iter().map(|b| format!("<brk id=\"{}\" max=\"{}\" man=\"1\"/>", b - 1, max - 1)).collect::<String>(), n = list.len()))
}

/// The sheet XML's header/footer and manual breaks.
pub(crate) fn read_sheet(xml: &str, ext: &mut crate::ext::SheetExt) {
    let Some(root) = parse(xml) else { return };
    if let Some(hf) = root.child("headerFooter") {
        let text = |n: &str| hf.child(n).map(|c| c.texts()).unwrap_or_default();
        ext.hf.header = split_sections(&text("oddHeader"));
        ext.hf.footer = split_sections(&text("oddFooter"));
        let apart = |flag: &str, header: &str, footer: &str| hf.attr(flag).is_some_and(|v| v == "1" || v == "true").then(|| (split_sections(&text(header)), split_sections(&text(footer))));
        ext.hf.first = apart("differentFirst", "firstHeader", "firstFooter");
        ext.hf.even = apart("differentOddEven", "evenHeader", "evenFooter");
        let tag = &xml[hf.span.0..hf.span.1];
        let open_end = tag.find('>').unwrap_or(0);
        let open = &tag[..open_end];
        ext.hf.attrs = open.split_once(char::is_whitespace).map(|(_, a)| a.trim_end_matches('/').trim().to_string()).unwrap_or_default();
        ext.hf.extra = hf.children.iter().filter(|c| !matches!(c.name.as_str(), "oddHeader" | "oddFooter")).map(|c| xml[c.span.0..c.span.1].to_string()).collect();
    }
    let brks = |n: &str| -> Vec<i32> {
        let mut v: Vec<i32> = root.child(n).map(|b| b.children.iter().filter(|k| k.attr("man").is_some_and(|m| m == "1" || m == "true")).filter_map(|k| k.attr("id")?.parse::<i32>().ok()).map(|id| id + 1).filter(|&b| b > 1).collect()).unwrap_or_default();
        v.sort_unstable(); v.dedup(); v
    };
    ext.row_breaks = brks("rowBreaks");
    ext.col_breaks = brks("colBreaks");
}

fn hf_xml(hf: &HeaderFooter) -> Option<String> {
    if hf.is_empty() && hf.attrs.is_empty() { return None }
    let part = |tag: &str, s: &[String; 3]| { let t = join_sections(s); if t.is_empty() { String::new() } else { format!("<{tag}>{}</{tag}>", esc(&t)) } };
    let attrs = if hf.attrs.is_empty() { String::new() } else { format!(" {}", hf.attrs) };
    Some(format!("<headerFooter{attrs}>{}{}{}</headerFooter>", part("oddHeader", &hf.header), part("oddFooter", &hf.footer), hf.extra))
}

/// Saving: rewrite what changed since the file was read.
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let (now, was) = (wb.x.sheet(&name), wb.x_orig.sheet(&name));
        if now.hf == was.hf && now.row_breaks == was.row_breaks && now.col_breaks == was.col_breaks { continue }
        let Some(mut xml) = pkg.text(&part) else { continue };
        let order = crate::preserve::SHEET_ORDER;
        if now.hf != was.hf { xml = crate::preserve::set_child(&xml, "headerFooter", order, hf_xml(&now.hf).as_deref()); }
        if now.row_breaks != was.row_breaks { xml = crate::preserve::set_child(&xml, "rowBreaks", order, breaks_xml("rowBreaks", &now.row_breaks, COLS).as_deref()); }
        if now.col_breaks != was.col_breaks { xml = crate::preserve::set_child(&xml, "colBreaks", order, breaks_xml("colBreaks", &now.col_breaks, ROWS).as_deref()); }
        pkg.put(&part, xml, None);
    }
}

/// One printed page: its rows and columns (1-based inclusive), without the
/// repeated titles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Page { pub rows: (i32, i32), pub cols: (i32, i32) }

/// How a sheet prints.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Paper size in points, after orientation.
    pub paper: (f32, f32),
    /// Left, right, top, bottom, header, footer in points.
    pub margins: [f32; 6],
    /// Zoom applied to the sheet (1 = 100%).
    pub scale: f32,
    /// Room the row/column headings take, in points (0 when off).
    pub heading: f32,
    /// Column widths / row heights in points at 100%, index = number - 1,
    /// covering every printed column and row (hidden ones are 0).
    pub widths: Vec<f32>,
    pub heights: Vec<f32>,
    pub title_rows: Option<(i32, i32)>,
    pub title_cols: Option<(i32, i32)>,
    pub pages: Vec<Page>,
}

impl Layout {
    /// The scaled size of rows / columns `a..=b`.
    pub fn span(&self, rows: bool, a: i32, b: i32) -> f32 {
        let v = if rows { &self.heights } else { &self.widths };
        (a.max(1)..=b).filter_map(|i| v.get(i as usize - 1)).sum::<f32>() * self.scale
    }
    /// Title rows / columns repeated before a page starting at `first`.
    pub fn titles_before(&self, rows: bool, first: i32) -> Option<(i32, i32)> {
        let t = if rows { self.title_rows } else { self.title_cols }?;
        (first > t.0).then(|| (t.0, t.1.min(first - 1)))
    }
}

/// Greedy bands over `sizes[a-1..b]` that fit `room` (the first band may
/// lose `lead(start)` to repeated titles); manual `breaks` start new bands.
/// An automatic break goes before a chart or picture (`keep`: its first and
/// last row / column) it would cut, unless that one needs more than a page.
fn bands(sizes: &[f32], a: i32, b: i32, room: f32, breaks: &[i32], keep: &[(i32, i32)], lead: impl Fn(i32) -> f32) -> Vec<(i32, i32)> {
    let whole = |&(first, last): &(i32, i32)| sizes[first as usize - 1..last as usize].iter().sum::<f32>() <= room - lead(first) + 0.01 && !breaks.iter().any(|b| (first + 1..=last).contains(b));

    let mut out = vec![];
    let mut s = a;
    while s <= b {
        let avail = room - lead(s);
        let (mut e, mut acc) = (s, 0.);
        while e <= b && (acc + sizes[e as usize - 1] <= avail || e == s) && !(e > s && breaks.contains(&e)) {
            acc += sizes[e as usize - 1];
            e += 1;
        }
        while e <= b && !breaks.contains(&e) && let Some(k) = keep.iter().find(|k| k.0 > s && k.0 < e && k.1 >= e && whole(k)) { e = k.0; }
        out.push((s, e - 1));
        s = e;
    }
    out
}

impl Workbook {
    fn builtin_name(&self, sheet: u32, name: &str) -> Option<String> {
        self.defined_names().into_iter().find(|(n, s, _)| n.eq_ignore_ascii_case(name) && *s == Some(sheet)).map(|(_, _, f)| f)
    }

    /// Replace (or with `None` remove) a sheet-scoped built-in name. Unions
    /// IronCalc's name validation rejects go in by rebuilding the model.
    fn set_builtin_name(&mut self, sheet: u32, name: &str, formula: Option<String>) -> Result<(), String> {
        if let Some((n, _, _)) = self.defined_names().into_iter().find(|(n, s, _)| n.eq_ignore_ascii_case(name) && *s == Some(sheet)) { self.model.delete_defined_name(&n, Some(sheet))?; }
        let Some(formula) = formula else { return Ok(()) };
        if self.model.new_defined_name(name, Some(sheet), &formula).is_ok() { return Ok(()) }
        let mut book = self.model.get_model().workbook.clone();
        let id = book.worksheets.get(sheet as usize).ok_or("Invalid sheet")?.sheet_id;
        book.defined_names.push(calc::types::DefinedName { name: name.into(), formula, sheet_id: Some(id) });
        let (s, r, c) = self.model.get_selected_cell();
        let range = self.selection();
        self.model = crate::UserModel::from_model(calc::Model::from_workbook(book, crate::LANG)?);
        let _ = self.model.set_selected_sheet(s);
        self.select((r, c), (if r == range.0 { range.2 } else { range.0 }, if c == range.1 { range.3 } else { range.1 }));
        // The new model starts out calculating; manual mode keeps its results.
        self.auto_evaluate();
        Ok(())
    }

    /// 打印区域: the areas of `sheet`'s `_xlnm.Print_Area` (empty: all).
    pub fn print_area(&self, sheet: u32) -> Vec<Rect> { self.builtin_name(sheet, "_xlnm.Print_Area").map(|f| parse_union(&f)).unwrap_or_default() }

    /// 设置打印区域 (one or several) / 取消打印区域 (none).
    pub fn set_print_area(&mut self, sheet: u32, areas: impl IntoIterator<Item = Rect>) -> Result<(), String> {
        let name = self.sheet_name(sheet).ok_or("Invalid sheet")?;
        let refs: Vec<String> = areas.into_iter().map(|a| abs_ref(&name, a)).collect();
        self.set_builtin_name(sheet, "_xlnm.Print_Area", (!refs.is_empty()).then(|| refs.join(",")))
    }

    /// 打印标题: rows repeated at the top, columns repeated at the left.
    pub fn print_titles(&self, sheet: u32) -> (Option<(i32, i32)>, Option<(i32, i32)>) {
        let (mut rows, mut cols) = (None, None);
        for (r1, c1, r2, c2) in self.builtin_name(sheet, "_xlnm.Print_Titles").map(|f| parse_union(&f)).unwrap_or_default() {
            if c1 == 1 && c2 == COLS { rows = Some((r1, r2)) } else if r1 == 1 && r2 == ROWS { cols = Some((c1, c2)) }
        }
        (rows, cols)
    }

    pub fn set_print_titles(&mut self, sheet: u32, rows: Option<(i32, i32)>, cols: Option<(i32, i32)>) -> Result<(), String> {
        let name = self.sheet_name(sheet).ok_or("Invalid sheet")?;
        let parts: Vec<String> = cols.map(|(a, b)| abs_ref(&name, (1, a, ROWS, b))).into_iter().chain(rows.map(|(a, b)| abs_ref(&name, (a, 1, b, COLS)))).collect();
        self.set_builtin_name(sheet, "_xlnm.Print_Titles", (!parts.is_empty()).then(|| parts.join(",")))
    }

    pub fn header_footer(&self, sheet: u32) -> HeaderFooter { self.sheet_name(sheet).map(|n| self.x.sheet(&n).hf).unwrap_or_default() }

    pub fn set_header_footer(&mut self, sheet: u32, header: [String; 3], footer: [String; 3]) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let hf = &mut self.x.sheet_mut(&name).hf;
        hf.header = header;
        hf.footer = footer;
    }

    /// Manual 分页符 of `sheet`: (rows, columns) that start a new page.
    pub fn page_breaks(&self, sheet: u32) -> (Vec<i32>, Vec<i32>) {
        let s = self.sheet_name(sheet).map(|n| self.x.sheet(&n)).unwrap_or_default();
        (s.row_breaks, s.col_breaks)
    }

    /// 插入分页符 at a cell: above its row and left of its column (only one
    /// of them in the first row / column).
    pub fn insert_page_break(&mut self, sheet: u32, row: i32, col: i32) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let s = self.x.sheet_mut(&name);
        for (list, at) in [(&mut s.row_breaks, row), (&mut s.col_breaks, col)] {
            if at > 1 && !list.contains(&at) { list.push(at); list.sort_unstable(); }
        }
    }

    /// 删除分页符 at a cell (the breaks on its top or left edge).
    pub fn remove_page_break(&mut self, sheet: u32, row: i32, col: i32) -> bool {
        let Some(name) = self.sheet_name(sheet) else { return false };
        let s = self.x.sheet_mut(&name);
        let before = s.row_breaks.len() + s.col_breaks.len();
        s.row_breaks.retain(|&b| b != row);
        s.col_breaks.retain(|&b| b != col);
        before != s.row_breaks.len() + s.col_breaks.len()
    }

    /// 重设所有分页符.
    pub fn reset_page_breaks(&mut self, sheet: u32) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let s = self.x.sheet_mut(&name);
        s.row_breaks.clear();
        s.col_breaks.clear();
    }

    /// 分页预览 drag: the break at `from` moves to `to` (`to` ≤ 1 removes
    /// it); an automatic break dragged becomes a manual one.
    pub fn move_page_break(&mut self, sheet: u32, rows: bool, from: i32, to: i32) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let s = self.x.sheet_mut(&name);
        let list = if rows { &mut s.row_breaks } else { &mut s.col_breaks };
        list.retain(|&b| b != from);
        if to > 1 && !list.contains(&to) { list.push(to); list.sort_unstable(); }
    }

    /// Pagination of `sheet` whose content reaches `rows` × `cols` (used
    /// range, merges and floating objects): print area, titles, scaling and
    /// manual breaks applied. Pages run across, then down. A print area prints
    /// whole, blank cells included; whole columns or rows end with the content.
    pub fn layout(&self, sheet: u32, rows: i32, cols: i32) -> Layout {
        let setup = self.page_setup(sheet);
        let (pw, ph) = match setup.paper { 1 => (612., 792.), 5 => (612., 1008.), 8 => (842., 1191.), 11 => (420., 595.), _ => (595., 842.) };
        let (pw, ph) = if setup.landscape { (ph, pw) } else { (pw, ph) };
        let m = setup.margins;
        let left = (m[0] as f32 * 72.).clamp(0., pw / 2. - 1.); let right = (m[1] as f32 * 72.).clamp(0., pw / 2. - 1.);
        let top = (m[2] as f32 * 72.).clamp(0., ph / 2. - 1.); let bottom = (m[3] as f32 * 72.).clamp(0., ph / 2. - 1.);
        let heading = if setup.headings { 18. } else { 0. };
        let (aw, ah) = ((pw - left - right - heading).max(1.), (ph - top - bottom - heading).max(1.));
        let mut areas: Vec<Rect> = self.print_area(sheet).into_iter().map(|(r1, c1, r2, c2)| (r1, c1, if r2 == ROWS { rows.max(r1) } else { r2 }, if c2 == COLS { cols.max(c1) } else { c2 })).collect();
        if areas.is_empty() && rows > 0 && cols > 0 { areas.push((1, 1, rows, cols)); }
        let (title_rows, title_cols) = self.print_titles(sheet);
        let mut need = areas.iter().fold((rows, cols), |n, a| (n.0.max(a.2), n.1.max(a.3)));
        if let Some(t) = title_rows { need.0 = need.0.max(t.1) }
        if let Some(t) = title_cols { need.1 = need.1.max(t.1) }
        let m = self.model.get_model();
        let widths: Vec<f32> = (1..=need.1).map(|c| if m.is_column_hidden(sheet, c).unwrap_or(false) { 0. } else { self.model.get_column_width(sheet, c).unwrap_or(90.) as f32 * 0.75 }).collect();
        // Rows without a record have the default height; asking the model for
        // each would search its records once per row of a long print area.
        let known: std::collections::HashSet<i32> = m.workbook.worksheet(sheet).map(|w| w.rows.iter().map(|r| r.r).collect()).unwrap_or_default();
        let heights: Vec<f32> = (1..=need.0).map(|r| if !known.contains(&r) { calc::ROW_HEIGHT_FACTOR as f32 * 16. * 0.75 } else if m.is_row_hidden(sheet, r).unwrap_or(false) { 0. } else { self.model.get_row_height(sheet, r).unwrap_or(25.) as f32 * 0.75 }).collect();
        let total = |v: &[f32], a: i32, b: i32| v[(a - 1) as usize..b as usize].iter().sum::<f32>().max(1.);
        let scale = if setup.fit && !areas.is_empty() {
            // One scale for the sheet: each print area fits the pages asked for.
            let mut ways = vec![];
            if setup.fit_h > 0 { ways.push((&heights, ah, setup.fit_h, title_rows, areas.iter().map(|a| (a.0, a.2)).collect::<Vec<_>>())); }
            if setup.fit_w > 0 { ways.push((&widths, aw, setup.fit_w, title_cols, areas.iter().map(|a| (a.1, a.3)).collect())); }
            let first = ways.iter().flat_map(|(v, room, pages, _, spans)| spans.iter().map(move |&(a, b)| room * *pages as f32 / total(v, a, b))).fold(1., f32::min);
            // Repeated titles take room on every page after the first:
            // shrink further until the real pagination fits.
            let fits = |s: f32| ways.iter().all(|(v, room, pages, t, spans)| {
                let sized: Vec<f32> = v.iter().map(|x| x * s).collect();
                let lead = |at: i32| t.filter(|t| at > t.0).map_or(0., |t| (t.0.max(1)..=t.1.min(at - 1)).filter_map(|i| sized.get(i as usize - 1)).sum());
                spans.iter().all(|&(a, b)| bands(&sized, a, b, *room, &[], &[], lead).len() as i32 <= *pages)
            });
            if fits(first) { first } else {
                let (mut lo, mut hi) = (first * 0.1, first);
                for _ in 0..24 { let mid = (lo + hi) / 2.; if fits(mid) { lo = mid } else { hi = mid } }
                lo
            }
        } else { setup.scale.clamp(10, 400) as f32 / 100. };
        let (sw, sh): (Vec<f32>, Vec<f32>) = (widths.iter().map(|w| w * scale).collect(), heights.iter().map(|h| h * scale).collect());
        let name = self.sheet_name(sheet).unwrap_or_default();
        let ext = self.x.sheet(&name);
        // Fit-to-page ignores manual breaks, as Excel does.
        let (rb, cb) = if setup.fit { (vec![], vec![]) } else { (ext.row_breaks.clone(), ext.col_breaks.clone()) };
        let mut layout = Layout { paper: (pw, ph), margins: [left, right, top, bottom, (setup.margins[4] as f32 * 72.).max(0.), (setup.margins[5] as f32 * 72.).max(0.)], scale, heading, widths, heights, title_rows, title_cols, pages: vec![] };
        let lead = |rows: bool, at: i32| layout.titles_before(rows, at).map_or(0., |(a, b)| layout.span(rows, a, b));
        let mut pages = vec![];
        let objects = self.object_cells(sheet, &layout);
        for &(r1, c1, r2, c2) in &areas {
            let within: Vec<Rect> = objects.iter().filter(|o| o.0 <= r2 && o.2 >= r1 && o.1 <= c2 && o.3 >= c1).map(|o| (o.0.max(r1), o.1.max(c1), o.2.min(r2), o.3.min(c2))).collect();
            // Moving a column break must not split a table that was whole on its
            // page; and a sheet made to fit keeps the pages it was measured for.
            let filled = if within.is_empty() { Default::default() } else { self.filled_columns(sheet, (r1, r2)) };
            let keep_cols: Vec<(i32, i32)> = within.iter().filter(|o| !(setup.fit && setup.fit_w > 0) && !(o.1..=o.3).any(|c| filled.contains(&c))).map(|o| (o.1, o.3)).collect();
            let keep_rows: Vec<(i32, i32)> = within.iter().filter(|_| !(setup.fit && setup.fit_h > 0)).map(|o| (o.0, o.2)).collect();
            let col_bands = bands(&sw, c1, c2, aw, &cb, &keep_cols, |s| lead(false, s));
            for rows in bands(&sh, r1, r2, ah, &rb, &keep_rows, |s| lead(true, s)) {
                for &cols in &col_bands { pages.push(Page { rows, cols }); }
            }
        }
        layout.pages = pages;
        layout
    }

    /// The cells the charts, pictures and shapes of `sheet` lie over.
    fn object_cells(&self, sheet: u32, layout: &Layout) -> Vec<Rect> {
        let Some(name) = self.sheet_name(sheet) else { return vec![] };
        let rects = self.charts.iter().filter(|c| c.sheet == name).filter_map(|c| self.chart_rect(c)).chain(self.x.drawings.iter().filter(|d| d.sheet == name).filter_map(|d| self.drawing_rect(d)));
        // First and last row / column between two points (a hair over an edge doesn't count).
        let span = |sizes: &[f32], from: f64, to: f64| {
            let (from, to, mut at, mut hit) = (from as f32 * 0.75 + 0.5, to as f32 * 0.75 - 0.5, 0., None);
            for (i, size) in sizes.iter().enumerate() {
                if at >= to { break }
                at += size;
                if at > from { hit = Some((hit.map_or(i as i32 + 1, |h: (i32, i32)| h.0), i as i32 + 1)); }
            }
            hit
        };
        rects.filter_map(|r| { let ((c1, c2), (r1, r2)) = (span(&layout.widths, r.x, r.x + r.width)?, span(&layout.heights, r.y, r.y + r.height)?); Some((r1, c1, r2, c2)) }).collect()
    }

    /// The columns with something in rows `r1..=r2`.
    fn filled_columns(&self, sheet: u32, (r1, r2): (i32, i32)) -> std::collections::HashSet<i32> {
        let m = self.model.get_model();
        let mut out: std::collections::HashSet<i32> = m.workbook.worksheet(sheet).map(|w| w.sheet_data.cells().filter(|(r, _, cell)| (r1..=r2).contains(r) && !matches!(cell.as_ref(), calc::types::Cell::EmptyCell { .. })).map(|(_, c, _)| c).collect()).unwrap_or_default();
        for m in self.model.get_merged_cells(sheet).unwrap_or_default() { if m.row <= r2 && m.last_row() >= r1 { out.extend(m.column..=m.last_column()); } }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    #[test]
    fn references_and_sections_parse() {
        assert_eq!(parse_union("'My, Sheet'!$A:$B,'My, Sheet'!$1:$2"), vec![(1, 1, ROWS, 2), (1, 1, 2, COLS)]);
        assert_eq!(parse_ref("Sheet1!$C$3:$A$1"), Some((1, 1, 3, 3)));
        assert_eq!(parse_areas("$A$1:$B$2, D1:E2"), Some(vec![(1, 1, 2, 2), (1, 4, 2, 5)]));
        assert!(parse_areas("$A$1:$B$2,nope").is_none() && parse_areas("A1,").is_none());
        assert_eq!(abs_ref("Sheet 1", (2, 1, 3, COLS)), "'Sheet 1'!$2:$3");
        assert_eq!(split_sections("&L左&C第 &P 页&R&&&D"), ["左".to_string(), "第 &P 页".into(), "&&&D".into()]);
        assert_eq!(join_sections(&["".into(), "x".into(), "&P".into()]), "&Cx&R&P");
        let cx = HfContext { page: 2, pages: 5, sheet: "S", file: "f.xlsx", date: "2026/1/2", time: "9:05" };
        assert_eq!(render_section("&\"Arial,Bold\"&12第 &P/&N 页 &A &F &D &T &K00FF00&&", &cx), "第 2/5 页 S f.xlsx 2026/1/2 9:05 &");
    }

    #[test]
    fn several_print_areas_round_trip_and_leave_manual_calculation_alone() {
        let mut w = Workbook::new("areas");
        w.model.set_user_input(0, 1, 1, "1").unwrap();
        w.model.set_user_input(0, 1, 2, "=A1*10").unwrap();
        w.set_calc_mode(crate::calcmode::CalcMode::Manual);
        w.model.set_user_input(0, 1, 1, "5").unwrap();
        let areas = vec![(1, 1, 2, 2), (1, 4, 2, 5)];
        w.set_print_area(0, areas.clone()).unwrap();
        assert_eq!((w.print_area(0), w.model.get_formatted_cell_value(0, 1, 2).unwrap()), (areas.clone(), "10".into()));
        // Still manual for the edits that follow.
        w.model.set_user_input(0, 1, 1, "6").unwrap();
        assert_eq!(w.model.get_formatted_cell_value(0, 1, 2).unwrap(), "10");
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "x").unwrap();
        assert_eq!(back.print_area(0), areas);
    }

    #[test]
    fn print_names_header_footer_and_breaks_round_trip() {
        let mut w = Workbook::new("print");
        w.model.new_sheet().unwrap();
        w.rename_sheet(1, "数据 表").unwrap();
        w.set_print_area(1, Some((2, 1, 40, 6))).unwrap();
        w.set_print_titles(1, Some((1, 2)), Some((1, 1))).unwrap();
        w.set_print_titles(0, Some((1, 1)), None).unwrap();
        w.set_header_footer(1, ["&D".into(), "报表".into(), String::new()], [String::new(), "第 &P 页，共 &N 页".into(), "&F".into()]);
        w.insert_page_break(1, 20, 4);
        w.insert_page_break(1, 30, 1);
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "x").unwrap();
        assert_eq!(back.print_area(1), vec![(2, 1, 40, 6)]);
        assert_eq!(back.print_titles(1), (Some((1, 2)), Some((1, 1))));
        assert_eq!(back.print_titles(0), (Some((1, 1)), None));
        assert_eq!(back.header_footer(1).header[1], "报表");
        assert_eq!(back.header_footer(1).footer, [String::new(), "第 &P 页，共 &N 页".into(), "&F".into()]);
        assert_eq!(back.page_breaks(1), (vec![20, 30], vec![4]));
        assert!(back.compatibility_report(FileKind::Xls).issues.iter().any(|i| i.code == "sheet.print-layout"));
        assert!(!back.compatibility_report(FileKind::Xlsx).issues.iter().any(|i| i.code == "sheet.print-layout"));
        // Unchanged, the sheet XML stays as it was; cleared, the elements go.
        let pkg = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        let sheet2 = pkg.text("xl/worksheets/sheet2.xml").unwrap();
        assert!(sheet2.contains("<rowBreaks count=\"2\"") && sheet2.contains("<oddFooter>"));
        let mut back = back;
        back.reset_page_breaks(1);
        back.set_header_footer(1, Default::default(), Default::default());
        back.set_print_area(1, None).unwrap();
        let again = Workbook::open(&back.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "x").unwrap();
        assert!(again.print_area(1).is_empty() && again.page_breaks(1) == (vec![], vec![]) && again.header_footer(1).is_empty());
        assert_eq!(again.print_titles(1), (Some((1, 2)), Some((1, 1))));
        // Breaks follow inserted and deleted rows.
        let mut w = again;
        w.insert_page_break(1, 10, 1);
        w.x_adjust(1, true, 5, 3, true);
        assert_eq!(w.page_breaks(1).0, vec![13]);
        w.x_adjust(1, true, 12, 4, false);
        assert_eq!(w.page_breaks(1).0, vec![12]);
    }

    #[test]
    fn foreign_header_footer_extras_survive_an_edit() {
        let mut w = Workbook::new("hf");
        w.fill(0, &[vec!["a".into()]]).unwrap();
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let part = "xl/worksheets/sheet1.xml";
        let xml = crate::preserve::set_child(&pkg.text(part).unwrap(), "headerFooter", crate::preserve::SHEET_ORDER, Some("<headerFooter differentFirst=\"1\"><oddHeader>&amp;CTitle</oddHeader><firstHeader>&amp;LCover</firstHeader></headerFooter>"));
        pkg.put(part, xml, None);
        let mut w = Workbook::open(&pkg.write(), FileKind::Xlsx, "x").unwrap();
        assert_eq!(w.header_footer(0).header[1], "Title");
        let mut f = w.header_footer(0).footer; f[2] = "&P".into();
        w.set_header_footer(0, w.header_footer(0).header, f);
        assert_eq!((w.header_footer(0).on_page(1).0[0].as_str(), w.header_footer(0).on_page(2).1[2].as_str()), ("Cover", "&P"));
        let xml = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap().text(part).unwrap();
        assert!(xml.contains("<headerFooter differentFirst=\"1\"><oddHeader>&amp;CTitle</oddHeader><oddFooter>&amp;R&amp;P</oddFooter><firstHeader>&amp;LCover</firstHeader></headerFooter>"), "{xml}");
    }

    /// The first page and even pages have their own header and footer when the
    /// file says so, blank ones included.
    #[test]
    fn first_and_even_pages_have_their_own_header_and_footer() {
        let read = |xml: &str| { let mut e = crate::ext::SheetExt::default(); read_sheet(&format!("<worksheet>{xml}</worksheet>"), &mut e); e.hf };
        let mid = |hf: &HeaderFooter| (1..=4).map(|p| { let (h, f) = hf.on_page(p); format!("{}|{}", h[1], f[1]) }).collect::<Vec<_>>();
        let all = "<oddHeader>&amp;Codd</oddHeader><oddFooter>&amp;Cof</oddFooter><evenHeader>&amp;Ceven</evenHeader><evenFooter>&amp;Cef</evenFooter><firstHeader>&amp;Cfirst</firstHeader><firstFooter>&amp;Cff</firstFooter>";
        for (attrs, want) in [
            ("", ["odd|of", "odd|of", "odd|of", "odd|of"]),
            ("differentFirst=\"0\" differentOddEven=\"false\"", ["odd|of", "odd|of", "odd|of", "odd|of"]),
            ("differentFirst=\"1\"", ["first|ff", "odd|of", "odd|of", "odd|of"]),
            ("differentOddEven=\"true\"", ["odd|of", "even|ef", "odd|of", "even|ef"]),
            ("differentFirst=\"1\" differentOddEven=\"1\"", ["first|ff", "even|ef", "odd|of", "even|ef"]),
        ] { assert_eq!(mid(&read(&format!("<headerFooter {attrs}>{all}</headerFooter>"))), want, "{attrs}"); }
        let blank = read("<headerFooter differentFirst=\"1\" differentOddEven=\"1\"><oddHeader>&amp;Codd</oddHeader><evenFooter>&amp;Cef</evenFooter></headerFooter>");
        assert_eq!(mid(&blank), ["|", "|ef", "odd|", "|ef"]);
    }

    #[test]
    fn layout_honours_area_titles_breaks_and_fit() {
        let mut w = Workbook::new("layout");
        // 100 rows × 3 columns: 18.75pt rows over A4's 734pt-high area.
        let rows: Vec<Vec<String>> = (1..=100).map(|r| vec![r.to_string(), "x".into(), "y".into()]).collect();
        w.fill(0, &rows).unwrap();
        let plain = w.layout(0, 100, 3);
        assert_eq!(plain.pages.len(), 3);
        assert_eq!(plain.pages[0], Page { rows: (1, 39), cols: (1, 3) });
        w.set_print_titles(0, Some((1, 2)), None).unwrap();
        let titled = w.layout(0, 100, 3);
        // Later pages lose two rows to the repeated titles.
        assert_eq!(titled.pages[1].rows, (40, 76));
        assert_eq!(titled.titles_before(true, 40), Some((1, 2)));
        assert_eq!(titled.titles_before(true, 1), None);
        w.set_print_area(0, Some((10, 1, 30, 2))).unwrap();
        w.insert_page_break(0, 20, 1);
        let area = w.layout(0, 100, 3);
        assert_eq!(area.pages.iter().map(|p| p.rows).collect::<Vec<_>>(), vec![(10, 19), (20, 30)]);
        assert_eq!(area.pages[0].cols, (1, 2));
        let mut ps = w.page_setup(0); ps.fit = true; ps.fit_w = 1; ps.fit_h = 1; w.set_page_setup(0, ps);
        let fit = w.layout(0, 100, 3);
        assert_eq!(fit.pages.len(), 1);
        assert!(fit.scale <= 1.);
    }

    /// A print area keeps its blank rows and columns: pages, manual breaks and
    /// 缩放到页 all count them. Whole columns or rows stop at the content.
    #[test]
    fn a_print_area_past_the_data_prints_whole() {
        let mut w = Workbook::new("blank");
        for r in 1..=10 { w.model.set_user_input(0, r, 1, "x").unwrap(); }
        w.model.set_rows_height(0, 60, 60, 100.).unwrap();
        w.set_print_area(0, Some((1, 1, 100, 2))).unwrap();
        w.insert_page_break(0, 50, 1);
        let rows = |l: &Layout| l.pages.iter().map(|p| p.rows).collect::<Vec<_>>();
        let l = w.layout(0, 10, 1);
        assert_eq!((l.heights.len(), l.widths.len(), l.heights[0], l.heights[59]), (100, 2, 18.75, 75.));
        assert_eq!(rows(&l), [(1, 39), (40, 49), (50, 85), (86, 100)]);
        assert!(l.pages.iter().all(|p| p.cols == (1, 2)));
        // A saved file and the page break preview agree.
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "x").unwrap();
        let p = back.page_preview(0);
        assert_eq!((p.pages.clone(), p.rows.clone(), p.cols), (l.pages, vec![(40, false), (50, true), (86, false)], vec![]));
        // One page tall: scaled for all 100 rows, not the 10 with data.
        let mut ps = w.page_setup(0); ps.fit = true; ps.fit_w = 1; ps.fit_h = 1; w.set_page_setup(0, ps.clone());
        let fit = w.layout(0, 10, 1);
        assert_eq!(rows(&fit), [(1, 100)]);
        assert!(fit.scale < 0.45, "{}", fit.scale);
        ps.fit = false; w.set_page_setup(0, ps);
        w.reset_page_breaks(0);
        for (area, page) in [((1, 1, ROWS, 2), Page { rows: (1, 10), cols: (1, 2) }), ((3, 1, 20, COLS), Page { rows: (3, 20), cols: (1, 1) }), ((15, 4, ROWS, 5), Page { rows: (15, 15), cols: (4, 5) }), ((12, 3, 14, 3), Page { rows: (12, 14), cols: (3, 3) })] {
            w.set_print_area(0, Some(area)).unwrap();
            assert_eq!(w.layout(0, 10, 1).pages, [page], "{area:?}");
        }
    }

    /// 缩放到页 with several print areas: each fits, whichever comes first.
    #[test]
    fn fit_to_pages_counts_every_print_area() {
        let mut w = Workbook::new("areas");
        w.model.set_user_input(0, 200, 26, "x").unwrap();
        let (narrow, wide, tall) = ((1, 1, 2, 1), (1, 3, 2, 26), (5, 1, 200, 1));
        let mut ps = w.page_setup(0); ps.fit = true;
        for titles in [None, Some((1, 1))] {
            w.set_print_titles(0, titles, titles).unwrap();
            for (fit_w, fit_h) in [(1, 0), (0, 1), (2, 1), (2, 3)] {
                (ps.fit_w, ps.fit_h) = (fit_w, fit_h);
                w.set_page_setup(0, ps.clone());
                let mut scales = vec![];
                for areas in [vec![narrow, wide, tall], vec![tall, wide, narrow], vec![wide, tall, narrow]] {
                    w.set_print_area(0, areas.clone()).unwrap();
                    let l = w.layout(0, 200, 26);
                    // How many pages wide and tall each area is.
                    let size = |a: Rect| { let of = |f: fn(&Page) -> (i32, i32)| l.pages.iter().filter(|p| p.rows.0 >= a.0 && p.rows.1 <= a.2 && p.cols.0 >= a.1 && p.cols.1 <= a.3).map(f).collect::<std::collections::BTreeSet<_>>().len() as i32; (of(|p| p.cols), of(|p| p.rows)) };
                    for a in areas { let s = size(a); assert!(s.0 > 0 && (fit_w == 0 || s.0 <= fit_w) && (fit_h == 0 || s.1 <= fit_h), "{a:?} {s:?} for {fit_w}×{fit_h}"); }
                    scales.push(l.scale);
                }
                assert!(scales[0] < 1. && scales.iter().all(|s| *s == scales[0]), "{scales:?}");
            }
        }
        // The areas alone need less shrinking than together.
        ps.fit_w = 1; ps.fit_h = 0; w.set_page_setup(0, ps);
        w.set_print_area(0, vec![narrow, tall]).unwrap();
        assert_eq!(w.layout(0, 200, 26).scale, 1.);
    }

    #[test]
    fn automatic_breaks_go_before_a_chart_or_picture_they_would_cut() {
        use crate::charts::ChartRect;
        let mut w = Workbook::new("cut");
        w.fill(0, &[vec!["月".into(), "量".into()], vec!["一".into(), "3".into()], vec!["二".into(), "4".into()]]).unwrap();
        let chart = w.chart_from_range(0, (1, 1, 3, 2), pureoffice_opc::chart::ChartKind::Line).unwrap();
        let part = w.add_chart(0, chart, Some((1, 1, 3, 2))).unwrap();
        // Which pages hold a part of the chart (90 × 25 px cells).
        let holds = |w: &Workbook| { let (rows, cols) = w.printed_extent(0); let l = w.layout(0, rows, cols); let o = w.object_cells(0, &l)[0]; l.pages.iter().filter(|p| p.rows.0 <= o.2 && p.rows.1 >= o.0 && p.cols.0 <= o.3 && p.cols.1 >= o.1).cloned().collect::<Vec<_>>() };
        // Columns F–K, past the right edge of the first page.
        w.set_chart_rect(&part, ChartRect { x: 460., y: 100., width: 500., height: 180. }).unwrap();
        assert_eq!(holds(&w), [Page { rows: (1, 12), cols: (6, 11) }]);
        // Down over the first page's end: the rows from there go to the next.
        w.set_chart_rect(&part, ChartRect { x: 100., y: 900., width: 300., height: 280. }).unwrap();
        assert_eq!(holds(&w), [Page { rows: (37, 48), cols: (1, 5) }]);
        // A table that reaches under the chart stays whole; the chart is cut.
        w.set_chart_rect(&part, ChartRect { x: 460., y: 100., width: 500., height: 180. }).unwrap();
        w.model.set_user_input(0, 1, 6, "合计").unwrap();
        assert_eq!(holds(&w).len(), 2);
        w.model.range_clear_contents(&crate::calc::expressions::types::Area { sheet: 0, row: 1, column: 6, width: 1, height: 1 }).unwrap();
        assert_eq!(holds(&w).len(), 1);
        // A manual break is where the user put it, and a chart wider than a page is cut.
        w.insert_page_break(0, 1, 8);
        assert_eq!(holds(&w).iter().map(|p| p.cols).collect::<Vec<_>>(), [(1, 7), (8, 11)]);
        w.reset_page_breaks(0);
        w.set_chart_rect(&part, ChartRect { x: 460., y: 100., width: 900., height: 180. }).unwrap();
        assert!(holds(&w).len() > 1);
        // Made to fit one page wide it is there already.
        let mut ps = w.page_setup(0); ps.fit = true; ps.fit_w = 1; ps.fit_h = 0; w.set_page_setup(0, ps);
        assert_eq!(holds(&w).len(), 1);
    }

    #[test]
    fn fit_to_pages_leaves_room_for_repeated_titles() {
        let mut w = Workbook::new("fit");
        for r in 1..=100 { w.model.set_user_input(0, r, 1, &r.to_string()).unwrap(); }
        for c in 1..=40 { w.model.set_user_input(0, 1, c, "x").unwrap(); }
        w.set_print_titles(0, Some((1, 1)), Some((1, 2))).unwrap();
        let mut ps = w.page_setup(0); ps.fit = true; ps.fit_w = 0; ps.fit_h = 2; w.set_page_setup(0, ps.clone());
        let tall = w.layout(0, 100, 1);
        assert_eq!(tall.pages.len(), 2, "{:?}", tall.pages);
        assert_eq!(tall.pages[1].rows.1, 100);
        // No smaller than needed: a little larger would spill onto a third page.
        let titled = |scale: f32| { let h: Vec<f32> = tall.heights.iter().map(|x| x * scale).collect(); let room = tall.paper.1 - tall.margins[2] - tall.margins[3] - tall.heading; bands(&h, 1, 100, room, &[], &[], |at| if at > 1 { h[0] } else { 0. }).len() };
        assert_eq!(titled(tall.scale), 2);
        assert_eq!(titled(tall.scale * 1.01), 3);
        // Columns too: two pages wide with two repeated columns.
        ps.fit_w = 2; ps.fit_h = 0; w.set_page_setup(0, ps);
        let wide = w.layout(0, 1, 40);
        assert_eq!(wide.pages.iter().map(|p| p.cols).collect::<std::collections::BTreeSet<_>>().len(), 2, "{:?}", wide.pages);
    }
}
