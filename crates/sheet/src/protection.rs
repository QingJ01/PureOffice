//! 保护: 锁定 / 隐藏公式 per cell, 保护工作表 (optional password, the
//! actions still allowed) and 保护工作簿 (structure). Separate from 文件加密,
//! which encrypts the whole package: these only ask the editor to refuse
//! changes, as OOXML defines them.
//!
//! IronCalc's styles carry no protection, so cell locks live in [`SheetExt`]
//! as rectangles over the default (locked, formula shown). Saving writes
//! them back as `<protection>` on cellXfs records — in place when every
//! reference to a record wants the same lock, otherwise on a copy.

use crate::ext::{Ext, SheetExt};
use crate::printing::Rect;
use crate::Workbook;
use pureoffice_opc::Package;
use pureoffice_opc::xml::{Node, parse};
use std::collections::{HashMap, HashSet};

const ROWS: i32 = 1_048_576;
const COLS: i32 = 16_384;
/// Excel's spin count for new protection passwords.
const SPIN: u32 = 100_000;
/// Empty cells written to carry a lock, at most (huge unlocked blocks beyond
/// this keep only the cells that exist).
const MAX_NEW_CELLS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellLock { pub locked: bool, pub hidden: bool }
impl Default for CellLock { fn default() -> Self { CellLock { locked: true, hidden: false } } }

/// A protection password as stored: the SHA hash, or the legacy 16-bit one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Password { pub algorithm: String, pub hash: String, pub salt: String, pub spin: u32, pub legacy: String }

impl Password {
    /// Empty: no password.
    pub fn new(password: &str) -> Password {
        if password.is_empty() { return Password::default() }
        let (hash, salt) = pureoffice_opc::crypto::protection_hash(password, SPIN);
        Password { algorithm: "SHA-512".into(), hash, salt, spin: SPIN, legacy: String::new() }
    }
    pub fn is_set(&self) -> bool { !self.hash.is_empty() || !self.legacy.is_empty() }
    pub fn verify(&self, password: &str) -> bool {
        if !self.hash.is_empty() { return pureoffice_opc::crypto::protection_verify(password, &self.algorithm, &self.hash, &self.salt, self.spin) }
        if !self.legacy.is_empty() { return u16::from_str_radix(&self.legacy, 16).ok() == Some(legacy_hash(password)) }
        true
    }
    /// `sheetProtection` names its attributes `algorithmName` …,
    /// `workbookProtection` `workbookAlgorithmName` ….
    fn key(prefix: &str, k: &str) -> String { if prefix.is_empty() { format!("{}{}", k[..1].to_lowercase(), &k[1..]) } else { format!("{prefix}{k}") } }
    fn read(n: &Node, prefix: &str) -> Password {
        let a = |k: &str| n.attr(&Self::key(prefix, k)).unwrap_or_default().to_string();
        Password { algorithm: a("AlgorithmName"), hash: a("HashValue"), salt: a("SaltValue"), spin: a("SpinCount").parse().unwrap_or(0), legacy: a("Password") }
    }
    fn attrs(&self, prefix: &str) -> String {
        let k = |s: &str| Self::key(prefix, s);
        let mut out = String::new();
        if !self.legacy.is_empty() { out += &format!(" {}=\"{}\"", k("Password"), self.legacy); }
        if !self.hash.is_empty() { out += &format!(" {}=\"{}\" {}=\"{}\" {}=\"{}\" {}=\"{}\"", k("AlgorithmName"), self.algorithm, k("HashValue"), self.hash, k("SaltValue"), self.salt, k("SpinCount"), self.spin); }
        out
    }
}

/// Excel's legacy 16-bit password hash (`password="CC1A"`).
pub fn legacy_hash(password: &str) -> u16 {
    let bytes: Vec<u8> = password.chars().map(|c| c as u32 as u8).take(15).collect();
    let mut h: u32 = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let v = (b as u32) << (i + 1);
        h ^= (v & 0x7FFF) | (v >> 15);
    }
    (h ^ bytes.len() as u32 ^ 0xCE4B) as u16
}

/// The `sheetProtection` options: attribute, 中文, English, and whether the
/// action is protected when the attribute is absent (the schema default).
pub const OPTIONS: [(&str, &str, &str, bool); 15] = [
    ("selectLockedCells", "选定锁定单元格", "Select locked cells", false),
    ("selectUnlockedCells", "选定未锁定的单元格", "Select unlocked cells", false),
    ("formatCells", "设置单元格格式", "Format cells", true),
    ("formatColumns", "设置列格式", "Format columns", true),
    ("formatRows", "设置行格式", "Format rows", true),
    ("insertColumns", "插入列", "Insert columns", true),
    ("insertRows", "插入行", "Insert rows", true),
    ("insertHyperlinks", "插入超链接", "Insert hyperlinks", true),
    ("deleteColumns", "删除列", "Delete columns", true),
    ("deleteRows", "删除行", "Delete rows", true),
    ("sort", "排序", "Sort", true),
    ("autoFilter", "使用自动筛选", "Use AutoFilter", true),
    ("pivotTables", "使用数据透视表", "Use PivotTable reports", true),
    ("objects", "编辑对象", "Edit objects", false),
    ("scenarios", "编辑方案", "Edit scenarios", false),
];

/// 保护工作表 of one sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetProtection {
    pub password: Password,
    /// Per [`OPTIONS`]: true = the action is refused.
    pub protected: [bool; 15],
}

impl SheetProtection {
    /// The dialog's defaults: selecting cells allowed, everything else
    /// (objects and scenarios included) refused.
    pub fn new(password: &str) -> SheetProtection {
        SheetProtection { password: Password::new(password), protected: std::array::from_fn(|i| i >= 2) }
    }
    pub fn allows(&self, option: &str) -> bool { OPTIONS.iter().position(|o| o.0 == option).is_none_or(|i| !self.protected[i]) }
    fn xml(&self) -> String {
        let mut out = format!("<sheetProtection{} sheet=\"1\"", self.password.attrs(""));
        for (i, (k, _, _, default)) in OPTIONS.iter().enumerate() {
            if self.protected[i] != *default { out += &format!(" {k}=\"{}\"", u8::from(self.protected[i])); }
        }
        out + "/>"
    }
}

/// 保护工作簿.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BookProtection { pub password: Password, pub structure: bool, pub windows: bool }

fn flag(v: Option<&str>, default: bool) -> bool { v.map_or(default, |v| v == "1" || v == "true") }

fn span_shift((a, b): (i32, i32), at: i32, n: i32, max: i32) -> Option<(i32, i32)> {
    if a == 1 && b == max { return Some((a, b)) }
    if n > 0 { return Some(if a >= at { ((a + n).min(max), (b + n).min(max)) } else if b >= at { (a, (b + n).min(max)) } else { (a, b) }) }
    let d = -n;
    let na = if a >= at + d { a - d } else if a >= at { at } else { a };
    let nb = if b >= at + d { b - d } else if b >= at { at - 1 } else { b };
    (nb >= na).then_some((na, nb))
}

/// Pieces of `r` outside `cut`.
fn subtract(r: Rect, cut: Rect) -> Vec<Rect> {
    let (r1, c1, r2, c2) = r;
    let (i1, j1, i2, j2) = (r1.max(cut.0), c1.max(cut.1), r2.min(cut.2), c2.min(cut.3));
    if i1 > i2 || j1 > j2 { return vec![r] }
    let mut out = vec![];
    if r1 < i1 { out.push((r1, c1, i1 - 1, c2)) }
    if i2 < r2 { out.push((i2 + 1, c1, r2, c2)) }
    if c1 < j1 { out.push((i1, c1, i2, j1 - 1)) }
    if j2 < c2 { out.push((i1, j2 + 1, i2, c2)) }
    out
}

fn overlaps(a: Rect, b: Rect) -> bool { a.0.max(b.0) <= a.2.min(b.2) && a.1.max(b.1) <= a.3.min(b.3) }

impl SheetExt {
    pub fn lock_at(&self, row: i32, col: i32) -> CellLock {
        self.locks.iter().rev().find(|(r, _)| (r.0..=r.2).contains(&row) && (r.1..=r.3).contains(&col)).map(|l| l.1).unwrap_or_default()
    }
    /// Whether every cell of `rect` is unlocked.
    fn all_unlocked(&self, rect: Rect) -> bool {
        let mut left = vec![rect];
        for (r, lock) in self.locks.iter().rev() {
            if left.is_empty() { break }
            if lock.locked { if left.iter().any(|p| overlaps(*p, *r)) { return false } } else { left = left.into_iter().flat_map(|p| subtract(p, *r)).collect(); }
        }
        left.is_empty()
    }
    pub(crate) fn shift_locks(&mut self, rows: bool, at: i32, n: i32) {
        self.locks = std::mem::take(&mut self.locks).into_iter().filter_map(|((r1, c1, r2, c2), l)| {
            if rows { span_shift((r1, r2), at, n, ROWS).map(|(a, b)| ((a, c1, b, c2), l)) } else { span_shift((c1, c2), at, n, COLS).map(|(a, b)| ((r1, a, r2, b), l)) }
        }).collect();
    }
}

/// The error a write into locked cells of a protected sheet returns.
pub const LOCKED: &str = "The range contains locked cells of a protected sheet";

impl Workbook {
    fn sheet_ext(&self, sheet: u32) -> Option<&SheetExt> { self.sheet_name(sheet).and_then(|n| self.x.sheets.get(&n)) }

    /// 锁定 / 隐藏 of one cell.
    pub fn cell_lock(&self, sheet: u32, row: i32, col: i32) -> CellLock { self.sheet_ext(sheet).map(|s| s.lock_at(row, col)).unwrap_or_default() }

    /// 设置单元格格式 › 保护 for a rectangle.
    pub fn set_cell_lock(&mut self, sheet: u32, rect: Rect, lock: CellLock) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let s = self.x.sheet_mut(&name);
        s.locks.retain(|(r, _)| !(rect.0 <= r.0 && rect.1 <= r.1 && r.2 <= rect.2 && r.3 <= rect.3));
        if !(s.locks.is_empty() && lock == CellLock::default()) { s.locks.push((rect, lock)); }
    }

    pub fn sheet_protection(&self, sheet: u32) -> Option<SheetProtection> { self.sheet_ext(sheet).and_then(|s| s.protection.clone()) }
    pub fn is_sheet_protected(&self, sheet: u32) -> bool { self.sheet_ext(sheet).is_some_and(|s| s.protection.is_some()) }

    /// 保护工作表 with `protected` options (see [`OPTIONS`]).
    pub fn protect_sheet(&mut self, sheet: u32, password: &str, protected: [bool; 15]) {
        let Some(name) = self.sheet_name(sheet) else { return };
        self.x.sheet_mut(&name).protection = Some(SheetProtection { password: Password::new(password), protected });
    }

    /// 撤销工作表保护: false (and still protected) when the password is wrong.
    pub fn unprotect_sheet(&mut self, sheet: u32, password: &str) -> bool {
        let Some(name) = self.sheet_name(sheet) else { return false };
        let s = self.x.sheet_mut(&name);
        if s.protection.as_ref().is_some_and(|p| !p.password.verify(password)) { return false }
        s.protection = None;
        true
    }

    /// Whether a protected sheet still allows `option` (an [`OPTIONS`] key).
    pub fn sheet_allows(&self, sheet: u32, option: &str) -> bool { self.sheet_protection(sheet).is_none_or(|p| p.allows(option)) }

    /// Whether the cells of `rect` may change: the sheet is unprotected, or
    /// they are all unlocked.
    pub fn range_editable(&self, sheet: u32, rect: Rect) -> bool {
        match self.sheet_ext(sheet) { Some(s) if s.protection.is_some() => s.all_unlocked(rect), _ => true }
    }

    /// Whether rows (else columns) `a..=b` may be deleted: they go whole, so
    /// every cell in them must be unlocked, not only the selected ones.
    pub fn can_delete(&self, sheet: u32, rows: bool, a: i32, b: i32) -> bool {
        self.sheet_allows(sheet, if rows { "deleteRows" } else { "deleteColumns" }) && self.range_editable(sheet, if rows { (a, 1, b, COLS) } else { (1, a, ROWS, b) })
    }

    /// 隐藏: the formula bar shows nothing for this cell.
    pub fn formula_hidden(&self, sheet: u32, row: i32, col: i32) -> bool {
        self.sheet_ext(sheet).is_some_and(|s| s.protection.is_some() && s.lock_at(row, col).hidden)
    }

    pub fn book_protection(&self) -> Option<BookProtection> { self.x.book.protection.clone() }
    pub fn protect_workbook(&mut self, password: &str, structure: bool, windows: bool) {
        self.x.book.protection = Some(BookProtection { password: Password::new(password), structure, windows });
    }
    pub fn unprotect_workbook(&mut self, password: &str) -> bool {
        if self.x.book.protection.as_ref().is_some_and(|p| !p.password.verify(password)) { return false }
        self.x.book.protection = None;
        true
    }
    /// 保护工作簿 › 结构: sheets can't be added, deleted, renamed, moved or hidden.
    pub fn structure_locked(&self) -> bool { self.x.book.protection.as_ref().is_some_and(|p| p.structure) }
}

// ---- xlsx ----

fn styles_part(pkg: &Package) -> Option<String> {
    let main = pkg.main_part()?;
    pkg.rels(&main).into_iter().find(|r| r.short_kind() == "styles" && !r.external).map(|r| r.target)
}

/// The `<cellXfs>` element's span and its `<xf>` records.
fn cell_xfs(styles: &str) -> Option<((usize, usize), Vec<String>)> {
    let root = parse(styles)?;
    let xfs = root.child("cellXfs")?;
    Some((xfs.span, xfs.children.iter().filter(|c| c.name == "xf").map(|c| styles[c.span.0..c.span.1].to_string()).collect()))
}

fn xf_lock(xf: &str) -> CellLock {
    let Some(n) = parse(xf) else { return CellLock::default() };
    n.child("protection").map_or(CellLock::default(), |p| CellLock { locked: flag(p.attr("locked"), true), hidden: flag(p.attr("hidden"), false) })
}

/// `xf` with exactly `lock` as its protection.
fn with_lock(xf: &str, lock: CellLock) -> String {
    let mut s = xf.to_string();
    if let (Some(a), Some(b)) = (s.find("<protection"), s.find("<protection").and_then(|a| s[a..].find("/>").map(|e| a + e + 2))) { s.replace_range(a..b, ""); }
    if let Some(i) = s.find(" applyProtection=\"") { let e = s[i + 18..].find('"').map_or(s.len(), |e| i + 19 + e); s.replace_range(i..e, ""); }
    let attrs = format!("{}{}", if lock.locked { "" } else { " locked=\"0\"" }, if lock.hidden { " hidden=\"1\"" } else { "" });
    let prot = format!("<protection{attrs}/>");
    let open_end = s.find('>').unwrap_or(s.len());
    if s[..open_end].ends_with('/') {
        format!("{} applyProtection=\"1\">{prot}</xf>", s[..open_end - 1].trim_end())
    } else {
        let body = s.rfind("</").unwrap_or(s.len());
        // Before extLst, after alignment.
        let at = s[..body].find("<extLst").unwrap_or(body);
        format!("{} applyProtection=\"1\">{}{prot}{}", &s[..open_end], &s[open_end + 1..at], &s[at..])
    }
}

fn cell_col(r: &str) -> Option<i32> {
    let letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    letters.to_ascii_uppercase().chars().try_fold(0i32, |n, c| Some(n * 26 + c as i32 - 'A' as i32 + 1)).filter(|n| *n > 0)
}

/// Rows of a sheet: (row number, its element, its cells with columns).
fn sheet_rows(data: &Node) -> Vec<(i32, &Node, Vec<(i32, &Node)>)> {
    let mut out = vec![];
    let mut last = 0;
    for row in data.children.iter().filter(|r| r.name == "row") {
        let r = row.attr("r").and_then(|v| v.parse().ok()).unwrap_or(last + 1);
        last = r;
        let mut col = 0;
        let cells = row.children.iter().filter(|c| c.name == "c").map(|c| { col = c.attr("r").and_then(cell_col).unwrap_or(col + 1); (col, c) }).collect();
        out.push((r, row, cells));
    }
    out
}

fn row_style(row: &Node) -> Option<u32> { flag(row.attr("customFormat"), false).then(|| row.attr("s").and_then(|s| s.parse().ok()).unwrap_or(0)) }

/// The locks a sheet's XML carries, as rectangles.
fn read_locks(xml: &str, xfs: &[CellLock]) -> Vec<(Rect, CellLock)> {
    let Some(root) = parse(xml) else { return vec![] };
    let lock_of = |s: Option<u32>| s.and_then(|s| xfs.get(s as usize).copied()).unwrap_or_default();
    let mut out: Vec<(Rect, CellLock)> = vec![];
    let mut col_locks: Vec<(i32, i32, CellLock)> = vec![];
    for col in root.child("cols").map(|c| c.children.iter().filter(|c| c.name == "col").collect::<Vec<_>>()).unwrap_or_default() {
        let (Some(a), Some(b)) = (col.attr("min").and_then(|v| v.parse().ok()), col.attr("max").and_then(|v| v.parse().ok())) else { continue };
        let l = lock_of(col.attr("style").and_then(|s| s.parse().ok()));
        if l != CellLock::default() { out.push(((1, a, ROWS, b), l)); col_locks.push((a, b, l)); }
    }
    let col_lock = |c: i32| col_locks.iter().find(|(a, b, _)| (*a..=*b).contains(&c)).map(|l| l.2).unwrap_or_default();
    let Some(data) = root.child("sheetData") else { return out };
    let rows = sheet_rows(data);
    for (r, row, _) in &rows {
        if let Some(s) = row_style(row) { let l = lock_of(Some(s)); if l != CellLock::default() { out.push(((*r, 1, *r, COLS), l)); } }
    }
    // Cell runs that differ from their row / column, merged down when equal.
    let mut open: HashMap<(i32, i32, CellLock), usize> = HashMap::new();
    for (r, row, cells) in &rows {
        let implied = |c: i32| row_style(row).map_or_else(|| col_lock(c), |s| lock_of(Some(s)));
        let mut runs: Vec<(i32, i32, CellLock)> = vec![];
        for (c, cell) in cells {
            let l = lock_of(Some(cell.attr("s").and_then(|s| s.parse().ok()).unwrap_or(0)));
            if l == implied(*c) { continue }
            match runs.last_mut() { Some(run) if run.1 + 1 == *c && run.2 == l => run.1 = *c, _ => runs.push((*c, *c, l)) }
        }
        let mut next = HashMap::new();
        for (a, b, l) in runs {
            match open.get(&(a, b, l)) {
                Some(&i) if out[i].0.2 == r - 1 => { out[i].0.2 = *r; next.insert((a, b, l), i); }
                _ => { out.push(((*r, a, *r, b), l)); next.insert((a, b, l), out.len() - 1); }
            }
        }
        open = next;
    }
    out
}

/// Reading: protection of every sheet and of the workbook.
pub(crate) fn read(pkg: &Package, x: &mut Ext) {
    let Some(main) = pkg.main_part() else { return };
    if let Some(root) = pkg.text(&main).and_then(|t| parse(&t)) && let Some(p) = root.child("workbookProtection") {
        let (structure, windows) = (flag(p.attr("lockStructure"), false), flag(p.attr("lockWindows"), false));
        let password = Password::read(p, "workbook");
        if structure || windows || password.is_set() { x.book.protection = Some(BookProtection { password, structure, windows }); }
    }
    let xfs: Vec<CellLock> = styles_part(pkg).and_then(|p| pkg.text(&p)).and_then(|s| cell_xfs(&s).map(|(_, v)| v.iter().map(|x| xf_lock(x)).collect())).unwrap_or_default();
    let any_lock = xfs.iter().any(|l| *l != CellLock::default());
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(xml) = pkg.text(&part) else { continue };
        let Some(root) = parse(&xml) else { continue };
        if let Some(p) = root.child("sheetProtection") && flag(p.attr("sheet"), false) {
            let protected = std::array::from_fn(|i| flag(p.attr(OPTIONS[i].0), OPTIONS[i].3));
            x.sheet_mut(&name).protection = Some(SheetProtection { password: Password::read(p, ""), protected });
        }
        if any_lock { let locks = read_locks(&xml, &xfs); if !locks.is_empty() { x.sheet_mut(&name).locks = locks; } }
    }
}

/// One `s` / `style` reference and the lock it should end up with.
#[derive(Clone, Copy)]
struct Want { base: u32, lock: CellLock }

/// A sheet's rewrite, in references; `render` turns it into XML.
struct Plan {
    /// Column styles as they stand (references the record must keep serving).
    col_refs: Vec<u32>,
    /// New `<cols>` items: (min, max, attributes without style, want).
    cols: Option<Vec<(i32, i32, String, Option<Want>)>>,
    /// Rows in order: (row, existing element span, new row style, cells).
    rows: Vec<(i32, Option<(usize, usize)>, Option<Want>, Vec<(i32, Option<(usize, usize)>, Want)>)>,
    data: Option<(usize, usize)>,
}

fn plan(xml: &str, locks: &[(Rect, CellLock)]) -> Option<Plan> {
    let root = parse(xml)?;
    let ext = SheetExt { locks: locks.to_vec(), ..Default::default() };
    let whole_col = |r: &Rect| r.0 == 1 && r.2 == ROWS;
    let whole_row = |r: &Rect| r.1 == 1 && r.3 == COLS && !whole_col(r);
    let col_lock = |c: i32| locks.iter().rev().find(|(r, _)| whole_col(r) && (r.1..=r.3).contains(&c)).map(|l| l.1);
    let row_lock = |row: i32| locks.iter().rev().find(|(r, _)| whole_row(r) && (r.0..=r.2).contains(&row)).map(|l| l.1);
    // Columns: split at every override edge, each piece keeping its attributes.
    let old_cols: Vec<(i32, i32, String, Option<u32>)> = root.child("cols").map(|c| c.children.iter().filter(|c| c.name == "col").filter_map(|c| {
        let attrs: String = c.attrs.iter().filter(|(k, _)| !matches!(k.as_str(), "min" | "max" | "style")).map(|(k, v)| format!(" {k}=\"{}\"", pureoffice_opc::xml::esc(v))).collect();
        Some((c.attr("min")?.parse().ok()?, c.attr("max")?.parse().ok()?, attrs, c.attr("style").and_then(|s| s.parse().ok())))
    }).collect()).unwrap_or_default();
    let col_base = |c: i32| old_cols.iter().find(|(a, b, _, _)| (*a..=*b).contains(&c)).and_then(|x| x.3);
    let cols = locks.iter().any(|(r, _)| whole_col(r)).then(|| {
        let mut edges: Vec<i32> = old_cols.iter().flat_map(|(a, b, _, _)| [*a, b + 1]).chain(locks.iter().filter(|(r, _)| whole_col(r)).flat_map(|(r, _)| [r.1, r.3 + 1])).filter(|e| *e <= COLS + 1).collect();
        edges.sort_unstable(); edges.dedup();
        let mut out: Vec<(i32, i32, String, Option<Want>)> = vec![];
        for w in edges.windows(2) {
            let (a, b) = (w[0], w[1] - 1);
            let old = old_cols.iter().find(|(x, y, _, _)| (*x..=*y).contains(&a));
            let want = col_lock(a).map(|lock| Want { base: old.and_then(|o| o.3).unwrap_or(0), lock }).or_else(|| old.and_then(|o| o.3).map(|base| Want { base, lock: CellLock::default() }));
            if old.is_none() && want.is_none() { continue }
            let attrs = old.map(|o| o.2.clone()).unwrap_or_default();
            match out.last_mut() { Some(l) if l.1 + 1 == a && l.2 == attrs && l.3.map(|w| (w.base, w.lock)) == want.map(|w| (w.base, w.lock)) => l.1 = b, _ => out.push((a, b, attrs, want)) }
        }
        out
    });
    let final_col = |c: i32| -> (u32, CellLock) { let base = col_base(c).unwrap_or(0); (base, col_lock(c).unwrap_or_default()) };
    let data = root.child("sheetData");
    let existing = data.map(sheet_rows).unwrap_or_default();
    let mut rows = vec![];
    // Rows the overrides need that the sheet doesn't have yet.
    let mut need: Vec<i32> = vec![];
    let mut budget = MAX_NEW_CELLS;
    for (r, _) in locks.iter().filter(|(r, _)| !whole_col(r)) {
        if (r.2 - r.0 + 1) as usize > budget { continue }
        budget -= (r.2 - r.0 + 1) as usize;
        need.extend(r.0..=r.2);
    }
    need.sort_unstable(); need.dedup();
    let have: HashSet<i32> = existing.iter().map(|e| e.0).collect();
    let mut all: Vec<(i32, Option<&(i32, &Node, Vec<(i32, &Node)>)>)> = existing.iter().map(|e| (e.0, Some(e))).chain(need.into_iter().filter(|r| !have.contains(r)).map(|r| (r, None))).collect();
    all.sort_by_key(|e| e.0);
    let mut budget = MAX_NEW_CELLS;
    for (r, row) in all {
        let old_style = row.and_then(|e| row_style(e.1));
        let rl = row_lock(r);
        let style = rl.map(|lock| Want { base: old_style.unwrap_or(0), lock }).or_else(|| old_style.map(|base| Want { base, lock: CellLock::default() }));
        let implied = |c: i32| -> (u32, CellLock) { match style { Some(w) => (w.base, w.lock), None => final_col(c) } };
        let mut cells: Vec<(i32, Option<(usize, usize)>, Want)> = row.map(|e| e.2.iter().map(|(c, n)| (*c, Some(n.span), Want { base: n.attr("s").and_then(|s| s.parse().ok()).unwrap_or(0), lock: ext.lock_at(r, *c) })).collect()).unwrap_or_default();
        let present: HashSet<i32> = cells.iter().map(|c| c.0).collect();
        for (rect, _) in locks.iter().filter(|(x, _)| !whole_col(x) && !whole_row(x) && (x.0..=x.2).contains(&r)) {
            for c in rect.1..=rect.3 {
                if present.contains(&c) || cells.iter().any(|x| x.0 == c) || budget == 0 { continue }
                let lock = ext.lock_at(r, c);
                let (base, implied_lock) = implied(c);
                if lock != implied_lock { budget -= 1; cells.push((c, None, Want { base, lock })); }
            }
        }
        cells.sort_by_key(|c| c.0);
        if row.is_none() && cells.is_empty() && rl.is_none() { continue }
        rows.push((r, row.map(|e| e.1.span), style.filter(|_| rl.is_some() || old_style.is_some()), cells));
    }
    Some(Plan { col_refs: old_cols.iter().filter_map(|c| c.3).collect(), cols, rows, data: data.map(|d| d.span) })
}

fn set_attr(tag: &str, name: &str, value: Option<String>) -> String {
    let mut s = tag.to_string();
    let key = format!(" {name}=\"");
    if let Some(i) = s.find(&key) { let e = s[i + key.len()..].find('"').map_or(s.len(), |e| i + key.len() + e + 1); s.replace_range(i..e, ""); }
    if let Some(v) = value { let at = s.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(s.len()); s.insert_str(at, &format!(" {name}=\"{v}\"")); }
    s
}

fn render(xml: &str, plan: &Plan, xf: &dyn Fn(Want) -> u32) -> String {
    let mut out = xml.to_string();
    if let Some((a, b)) = plan.data {
        let mut data = String::from("<sheetData>");
        for (r, span, style, cells) in &plan.rows {
            let body: String = cells.iter().map(|(c, span, w)| match span {
                Some((a, b)) => {
                    let cell = &xml[*a..*b];
                    let end = cell.find('>').unwrap_or(cell.len());
                    let (open, rest) = cell.split_at(if cell[..end].ends_with('/') { end - 1 } else { end });
                    let s = xf(*w);
                    format!("{}{rest}", set_attr(open, "s", (s != 0).then(|| s.to_string())))
                }
                None => format!("<c r=\"{}{r}\" s=\"{}\"/>", crate::column_name(*c), xf(*w)),
            }).collect();
            let (open, close) = match span {
                Some((a, b)) => {
                    let row = &xml[*a..*b];
                    let end = row.find('>').unwrap_or(row.len());
                    let open = if row[..end].ends_with('/') { &row[..end - 1] } else { &row[..end] };
                    (open.trim_end().to_string(), "</row>")
                }
                None => (format!("<row r=\"{r}\""), "</row>"),
            };
            let open = match style { Some(w) => set_attr(&set_attr(&open, "s", Some(xf(*w).to_string())), "customFormat", Some("1".into())), None => open };
            if body.is_empty() { data += &format!("{open}/>") } else { data += &format!("{open}>{body}{close}") }
        }
        data += "</sheetData>";
        out.replace_range(a..b, &data);
    }
    if let Some(cols) = &plan.cols {
        let items: String = cols.iter().map(|(a, b, attrs, w)| format!("<col min=\"{a}\" max=\"{b}\"{attrs}{}/>", w.map(|w| format!(" style=\"{}\"", xf(w))).unwrap_or_default())).collect();
        out = crate::preserve::set_child(&out, "cols", crate::preserve::SHEET_ORDER, (!items.is_empty()).then(|| format!("<cols>{items}</cols>")).as_deref());
    }
    out
}

/// Saving: protection elements that changed, and the cell locks (always,
/// as IronCalc's styles drop them).
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    if wb.x.book.protection != wb.x_orig.book.protection && let Some(xml) = pkg.text(&main) {
        let el = wb.x.book.protection.as_ref().map(|p| format!("<workbookProtection{}{}{}/>", p.password.attrs("workbook"), if p.structure { " lockStructure=\"1\"" } else { "" }, if p.windows { " lockWindows=\"1\"" } else { "" }));
        pkg.put(&main, crate::preserve::set_child(&xml, "workbookProtection", crate::preserve::BOOK_ORDER, el.as_deref()), None);
    }
    let parts = crate::preserve::sheet_parts(pkg, &main);
    for (name, part) in &parts {
        let (now, was) = (wb.x.sheets.get(name).and_then(|s| s.protection.as_ref()), wb.x_orig.sheets.get(name).and_then(|s| s.protection.as_ref()));
        if now == was { continue }
        let Some(xml) = pkg.text(part) else { continue };
        pkg.put(part, crate::preserve::set_child(&xml, "sheetProtection", crate::preserve::SHEET_ORDER, now.map(|p| p.xml()).as_deref()), None);
    }
    if !wb.x.sheets.values().any(|s| !s.locks.is_empty()) { return }
    let Some(styles) = styles_part(pkg) else { return };
    let Some(sxml) = pkg.text(&styles) else { return };
    let Some((span, mut xfs)) = cell_xfs(&sxml) else { return };
    let plans: Vec<(String, String, Plan)> = parts.iter().filter_map(|(name, part)| {
        let xml = pkg.text(part)?;
        let locks = wb.x.sheets.get(name).map(|s| s.locks.as_slice()).unwrap_or_default();
        let p = plan(&xml, locks)?;
        Some((part.clone(), xml, p))
    }).collect();
    // Which locks each record is wanted with; record 0 also styles every absent cell.
    let mut uses: HashMap<u32, HashSet<CellLock>> = HashMap::new();
    uses.entry(0).or_default().insert(CellLock::default());
    for (_, _, p) in &plans {
        let wants = p.cols.iter().flatten().filter_map(|c| c.3).chain(p.rows.iter().flat_map(|r| r.2.into_iter().chain(r.3.iter().map(|c| c.2))));
        let kept = p.col_refs.iter().filter(|_| p.cols.is_none()).map(|&base| Want { base, lock: CellLock::default() });
        for w in wants.chain(kept) { uses.entry(if (w.base as usize) < xfs.len() { w.base } else { 0 }).or_default().insert(w.lock); }
    }
    let n = xfs.len();
    let mut made: HashMap<(u32, CellLock), u32> = HashMap::new();
    for (&base, locks) in &uses {
        if base == 0 || locks.len() != 1 { continue }
        let lock = *locks.iter().next().unwrap();
        if lock != CellLock::default() { xfs[base as usize] = with_lock(&xfs[base as usize], lock); made.insert((base, lock), base); }
    }
    for (_, _, p) in &plans {
        let wants = p.cols.iter().flatten().filter_map(|c| c.3).chain(p.rows.iter().flat_map(|r| r.2.into_iter().chain(r.3.iter().map(|c| c.2))));
        for w in wants {
            let base = if (w.base as usize) < n { w.base } else { 0 };
            if w.lock == CellLock::default() || made.contains_key(&(base, w.lock)) { continue }
            xfs.push(with_lock(&xfs[base as usize].clone(), w.lock));
            made.insert((base, w.lock), xfs.len() as u32 - 1);
        }
    }
    let xf = |w: Want| { let base = if (w.base as usize) < n { w.base } else { 0 }; if w.lock == CellLock::default() { base } else { made[&(base, w.lock)] } };
    for (part, xml, p) in &plans {
        let locks = parts.iter().find(|(_, q)| q == part).and_then(|(name, _)| wb.x.sheets.get(name)).is_some_and(|s| !s.locks.is_empty());
        if locks { pkg.put(part, render(xml, p, &xf), None); }
    }
    let mut styles_xml = sxml.clone();
    let root = parse(&sxml[span.0..span.1]);
    let attrs: String = root.map(|r| r.attrs.iter().filter(|(k, _)| k != "count").map(|(k, v)| format!(" {k}=\"{v}\"")).collect()).unwrap_or_default();
    styles_xml.replace_range(span.0..span.1, &format!("<cellXfs count=\"{}\"{attrs}>{}</cellXfs>", xfs.len(), xfs.concat()));
    pkg.put(&styles, styles_xml, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    fn styled(w: &mut Workbook) {
        w.fill(0, &[vec!["a".into(), "b".into(), "=1+1".into()], vec!["c".into(), "d".into(), "e".into()]]).unwrap();
        w.select((1, 1), (1, 1));
        w.model.update_range_style(&w.area(), "font.b", "true").unwrap();
    }

    /// A paste is as large as what was copied, whatever is selected.
    #[test]
    fn a_paste_reaching_locked_cells_is_refused_whole() {
        let mut w = Workbook::new("paste");
        for (r, c, v) in [(1, 1, "keep"), (1, 2, "=2*3"), (5, 1, "p"), (5, 2, "q")] { w.model.set_user_input(0, r, c, v).unwrap(); }
        w.model.evaluate();
        for free in [(1, 1, 1, 1), (3, 1, 6, 2)] { w.set_cell_lock(0, free, CellLock { locked: false, hidden: false }); }
        w.protect_sheet(0, "", SheetProtection::new("").protected);
        w.select((5, 1), (5, 2));
        let clip = w.copy().unwrap();
        let cells = |w: &Workbook, r: i32| [1, 2].map(|c| w.model.get_cell_content(0, r, c).unwrap());
        let locked = Err(LOCKED.to_string());
        w.select((1, 1), (1, 1));
        assert_eq!(w.paste(Some(&clip), &clip.csv, false), locked);
        assert_eq!(w.paste(Some(&clip), &clip.csv, true), locked);
        assert_eq!(w.paste(None, "x\ty", false), locked);
        assert_eq!(w.paste(None, "x\ny", false), locked);
        assert_eq!(w.paste_part(&clip, Some(&clip.vals), false), locked);
        assert_eq!(w.paste_part(&clip, Some(&clip.text), true), locked);
        assert_eq!(w.paste_part(&clip, None, true), locked);
        assert_eq!((cells(&w, 1), cells(&w, 5)), (["keep".into(), "=2*3".into()], ["p".into(), "q".into()]));
        // What fits the unlocked cells goes in.
        assert_eq!(w.paste(None, "x", false), Ok(()));
        w.select((3, 1), (3, 1));
        assert_eq!(w.paste(Some(&clip), &clip.csv, true), Ok(()));
        assert_eq!((cells(&w, 1), cells(&w, 3), cells(&w, 5)), (["x".into(), "=2*3".into()], ["p".into(), "q".into()], [String::new(), String::new()]));
        assert_eq!(w.paste_part(&clip, Some(&clip.vals), true), Ok(()));
        assert_eq!(w.paste(None, "1\t2\n3\t4", false), Ok(()));
        assert_eq!((cells(&w, 3), cells(&w, 4)), (["1".into(), "2".into()], ["3".into(), "4".into()]));
        // Cut before its cells were locked: they stay.
        w.select((4, 1), (4, 2));
        let clip = w.copy().unwrap();
        w.unprotect_sheet(0, "");
        w.set_cell_lock(0, (4, 1, 4, 2), CellLock { locked: true, hidden: false });
        w.protect_sheet(0, "", SheetProtection::new("").protected);
        w.select((5, 1), (5, 1));
        assert_eq!(w.paste(Some(&clip), &clip.csv, true), locked);
        assert_eq!(w.paste(Some(&clip), &clip.csv, false), Ok(()));
        assert_eq!((cells(&w, 4), cells(&w, 5)), (["3".into(), "4".into()], ["3".into(), "4".into()]));
    }

    #[test]
    fn locks_protection_and_passwords_round_trip() {
        let mut w = Workbook::new("prot");
        styled(&mut w);
        let unlocked = CellLock { locked: false, hidden: false };
        w.set_cell_lock(0, (1, 2, 2, 2), unlocked);
        w.set_cell_lock(0, (1, 3, 1, 3), CellLock { locked: true, hidden: true });
        w.set_cell_lock(0, (5, 4, 6, 5), unlocked);
        w.set_cell_lock(0, (1, 7, ROWS, 7), unlocked);
        w.set_cell_lock(0, (9, 1, 9, COLS), unlocked);
        let mut opts = SheetProtection::new("").protected;
        opts[2] = false;
        w.protect_sheet(0, "秘密", opts);
        w.protect_workbook("book", true, false);
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "x").unwrap();
        for (r, c, l) in [(1, 1, CellLock::default()), (1, 2, unlocked), (2, 2, unlocked), (1, 3, CellLock { locked: true, hidden: true }), (5, 4, unlocked), (6, 5, unlocked), (7, 5, CellLock::default()), (500, 7, unlocked), (9, 300, unlocked), (10, 1, CellLock::default())] {
            assert_eq!(back.cell_lock(0, r, c), l, "{r},{c}");
        }
        assert!(back.model.get_cell_style(0, 1, 1).unwrap().font.b);
        let p = back.sheet_protection(0).unwrap();
        assert!(p.allows("formatCells") && !p.allows("insertRows") && p.allows("selectLockedCells") && !p.allows("objects"));
        assert!(p.password.verify("秘密") && !p.password.verify("x"));
        assert!(back.structure_locked() && back.book_protection().unwrap().password.verify("book"));
        assert!(back.formula_hidden(0, 1, 3) && !back.formula_hidden(0, 1, 1));
        assert!(back.range_editable(0, (1, 2, 2, 2)) && back.range_editable(0, (100, 7, 200, 7)) && !back.range_editable(0, (1, 1, 2, 2)) && !back.range_editable(0, (1, 7, ROWS, 8)));
        // Saving again neither grows the style table nor moves the locks.
        let again = back.save(FileKind::Xlsx).unwrap();
        let count = |b: &[u8]| { let p = Package::read(b).unwrap(); cell_xfs(&p.text("xl/styles.xml").unwrap()).unwrap().1.len() };
        let back2 = Workbook::open(&again, FileKind::Xlsx, "x").unwrap();
        assert_eq!(count(&again), count(&back2.save(FileKind::Xlsx).unwrap()));
        assert_eq!(back2.cell_lock(0, 5, 4), unlocked);
        // Unprotecting needs the password.
        let mut w = back2;
        assert!(!w.unprotect_sheet(0, "wrong") && w.is_sheet_protected(0));
        assert!(w.unprotect_sheet(0, "秘密") && !w.is_sheet_protected(0));
        assert!(!w.unprotect_workbook("nope") && w.unprotect_workbook("book"));
        let plain = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "x").unwrap();
        assert!(plain.sheet_protection(0).is_none() && plain.book_protection().is_none());
        let xml = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/workbook.xml").unwrap();
        assert!(!xml.contains("workbookProtection"));
    }

    #[test]
    fn sorting_a_range_with_locked_cells_is_refused() {
        let mut w = Workbook::new("prot");
        w.fill(0, &[vec!["名".into(), "数".into()], vec!["b".into(), "2".into()], vec!["a".into(), "1".into()]]).unwrap();
        // Only B2 is unlocked; sorting is allowed by the protection options.
        w.set_cell_lock(0, (2, 2, 2, 2), CellLock { locked: false, hidden: false });
        let mut opts = SheetProtection::new("").protected;
        let sort = OPTIONS.iter().position(|o| o.0 == "sort").unwrap();
        opts[sort] = false;
        w.protect_sheet(0, "", opts);
        let key = [crate::tools::SortKey { column: 2, desc: false }];
        assert_eq!(w.sort_by_keys(0, (1, 1, 3, 2), &key, true), Err(LOCKED.into()));
        assert_eq!(w.sort_by_keys(0, (2, 1, 3, 2), &key, false), Err(LOCKED.into()));
        assert_eq!(w.remove_duplicates(0, (1, 1, 3, 2), &[1], true), Err(LOCKED.into()));
        assert_eq!(w.model.get_formatted_cell_value(0, 2, 1).unwrap(), "b");
        // Unlocking the rows lets the sort through.
        w.set_cell_lock(0, (2, 1, 3, 2), CellLock { locked: false, hidden: false });
        w.sort_by_keys(0, (1, 1, 3, 2), &key, true).unwrap();
        assert_eq!(w.model.get_formatted_cell_value(0, 2, 1).unwrap(), "a");
    }

    #[test]
    fn error_check_conversion_leaves_locked_cells_alone() {
        let mut w = Workbook::new("prot");
        w.model.set_user_input(0, 1, 1, "'1").unwrap();
        w.model.set_user_input(0, 2, 1, "'2").unwrap();
        w.set_cell_lock(0, (1, 1, 1, 1), CellLock { locked: false, hidden: false });
        w.protect_sheet(0, "", SheetProtection::new("").protected);
        assert_eq!(w.convert_text_number(0, 1, 1), Ok(()));
        assert_eq!(w.convert_text_number(0, 2, 1), Err(LOCKED.into()));
        assert_eq!(w.model.get_cell_content(0, 2, 1).unwrap(), "'2");
    }

    #[test]
    fn text_to_columns_does_not_write_into_locked_cells() {
        let mut w = Workbook::new("prot");
        w.model.set_user_input(0, 1, 1, "left,right").unwrap();
        w.model.set_user_input(0, 1, 2, "keep").unwrap();
        // A1 is unlocked, B1 (where "right" would go) is locked.
        w.set_cell_lock(0, (1, 1, 1, 1), CellLock { locked: false, hidden: false });
        w.protect_sheet(0, "", SheetProtection::new("").protected);
        let split = crate::tools::Split::Delimited { chars: vec![','], merge: false };
        assert_eq!(w.text_to_columns(0, 1, (1, 1), &split), Err(LOCKED.into()));
        assert_eq!(w.model.get_formatted_cell_value(0, 1, 1).unwrap(), "left,right");
        assert_eq!(w.model.get_formatted_cell_value(0, 1, 2).unwrap(), "keep");
        w.set_cell_lock(0, (1, 2, 1, 2), CellLock { locked: false, hidden: false });
        assert_eq!(w.text_to_columns(0, 1, (1, 1), &split), Ok(2));
        assert_eq!(w.model.get_formatted_cell_value(0, 1, 2).unwrap(), "right");
    }

    #[test]
    fn advanced_filter_does_not_copy_over_locked_cells() {
        let mut w = Workbook::new("prot");
        w.fill(0, &[vec!["名".into()], vec!["a".into()], vec![], vec!["名".into()]]).unwrap();
        w.model.new_sheet().unwrap();
        w.model.set_user_input(1, 2, 1, "keep").unwrap();
        // Sheet2 is protected with only A1 unlocked: copying 2 rows there would clear A2.
        w.set_cell_lock(1, (1, 1, 1, 1), CellLock { locked: false, hidden: false });
        w.protect_sheet(1, "", SheetProtection::new("").protected);
        assert_eq!(w.advanced_filter(0, (1, 1, 2, 1), (0, (4, 1, 4, 1)), Some((1, 1, 1)), false), Err(LOCKED.into()));
        assert_eq!(w.model.get_formatted_cell_value(1, 2, 1).unwrap(), "keep");
        assert!(w.model.get_formatted_cell_value(1, 1, 1).unwrap().is_empty());
        // Unlocked, the copy goes through.
        w.set_cell_lock(1, (1, 1, 2, 1), CellLock { locked: false, hidden: false });
        assert_eq!(w.advanced_filter(0, (1, 1, 2, 1), (0, (4, 1, 4, 1)), Some((1, 1, 1)), false), Ok(1));
        assert_eq!(w.model.get_formatted_cell_value(1, 2, 1).unwrap(), "a");
    }

    #[test]
    fn foreign_protection_reads_legacy_hashes_and_stays_verbatim() {
        let mut w = Workbook::new("legacy");
        w.fill(0, &[vec!["x".into()]]).unwrap();
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let part = "xl/worksheets/sheet1.xml";
        let hash = format!("{:04X}", legacy_hash("abc"));
        let el = format!("<sheetProtection password=\"{hash}\" sheet=\"1\" objects=\"1\" scenarios=\"1\" sort=\"0\"/>");
        pkg.put(part, crate::preserve::set_child(&pkg.text(part).unwrap(), "sheetProtection", crate::preserve::SHEET_ORDER, Some(&el)), None);
        let mut w = Workbook::open(&pkg.write(), FileKind::Xlsx, "x").unwrap();
        let p = w.sheet_protection(0).unwrap();
        assert!(p.password.verify("abc") && !p.password.verify("abd") && p.allows("sort") && !p.allows("objects"));
        w.fill(0, &[vec![String::new(), "y".into()]]).unwrap();
        let xml = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap().text(part).unwrap();
        assert!(xml.contains(&el), "{xml}");
        assert_eq!(legacy_hash("password"), 0x83AF);
    }

    #[test]
    fn locks_follow_inserted_rows_and_editability_checks_rects() {
        let mut w = Workbook::new("shift");
        let unlocked = CellLock { locked: false, hidden: false };
        w.set_cell_lock(0, (3, 2, 5, 3), unlocked);
        w.protect_sheet(0, "", SheetProtection::new("").protected);
        assert!(w.range_editable(0, (3, 2, 5, 3)) && !w.range_editable(0, (2, 2, 5, 3)));
        w.x_adjust(0, true, 2, 2, true);
        assert_eq!(w.cell_lock(0, 5, 2), unlocked);
        assert_eq!(w.cell_lock(0, 3, 2), CellLock::default());
        w.x_adjust(0, false, 1, 1, false);
        assert_eq!(w.cell_lock(0, 5, 1), unlocked);
        // Relocking part of a range wins over the earlier unlock.
        w.set_cell_lock(0, (6, 1, 6, 1), CellLock::default());
        assert!(!w.range_editable(0, (5, 1, 7, 2)) && w.range_editable(0, (5, 1, 5, 2)));
    }

    #[test]
    fn rows_and_columns_are_deleted_only_when_wholly_unlocked() {
        let mut w = Workbook::new("delete");
        let unlocked = CellLock { locked: false, hidden: false };
        w.set_cell_lock(0, (1, 1, 1, 1), unlocked);
        assert!(w.can_delete(0, true, 1, 1), "nothing is locked on an unprotected sheet");
        let mut protected = SheetProtection::new("").protected;
        for (i, o) in OPTIONS.iter().enumerate() { if matches!(o.0, "deleteRows" | "deleteColumns") { protected[i] = false; } }
        w.protect_sheet(0, "", protected);
        assert!(w.range_editable(0, (1, 1, 1, 1)) && !w.can_delete(0, true, 1, 1) && !w.can_delete(0, false, 1, 1));
        w.set_cell_lock(0, (2, 1, 3, COLS), unlocked);
        w.set_cell_lock(0, (1, 4, ROWS, 4), unlocked);
        assert!(w.can_delete(0, true, 2, 3) && !w.can_delete(0, true, 1, 2));
        assert!(w.can_delete(0, false, 4, 4) && !w.can_delete(0, false, 4, 5));
        w.protect_sheet(0, "", SheetProtection::new("").protected);
        assert!(!w.can_delete(0, true, 2, 3), "the option is off");
    }
}
