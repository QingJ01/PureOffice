//! Worksheet protection: OOXML `sheetProtection` state, password hashes and
//! permission checks. This is separate from file encryption/open passwords.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use quick_xml::escape::escape;
use quick_xml::{Reader, events::Event};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::collections::HashMap;

use crate::{Package, Workbook};

/// What a protected sheet asks before an edit. The names match Excel's
/// permission checkboxes, not the inverted XML attributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetProtectionOp {
    EditLockedCell,
    FormatCells,
    FormatColumns,
    FormatRows,
    InsertColumns,
    InsertRows,
    InsertHyperlinks,
    DeleteColumns,
    DeleteRows,
    SelectLockedCells,
    SelectUnlockedCells,
    Sort,
    AutoFilter,
    PivotTables,
    EditObjects,
    EditScenarios,
}

/// Password data carried by `<sheetProtection>`. Legacy is the 15-bit
/// SpreadsheetML hash; modern files use the agile iterative hash attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetPassword {
    Legacy(u16),
    Modern {
        algorithm: String,
        hash: String,
        salt: String,
        spin_count: u32,
    },
}

/// Worksheet-protection options in user-permission form: `true` means the
/// operation is allowed. `objects` / `scenarios` mean those objects may be
/// edited. Defaults match Excel's 保护工作表 dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetProtectionOptions {
    pub content: bool,
    pub objects: bool,
    pub scenarios: bool,
    pub format_cells: bool,
    pub format_columns: bool,
    pub format_rows: bool,
    pub insert_columns: bool,
    pub insert_rows: bool,
    pub insert_hyperlinks: bool,
    pub delete_columns: bool,
    pub delete_rows: bool,
    pub select_locked: bool,
    pub select_unlocked: bool,
    pub sort: bool,
    pub auto_filter: bool,
    pub pivot_tables: bool,
    /// Unknown attributes are retained so future Office features survive a
    /// save even though PureOffice does not interpret them yet.
    pub extra_attrs: Vec<(String, String)>,
}

impl Default for SheetProtectionOptions {
    fn default() -> Self {
        SheetProtectionOptions {
            content: false,
            objects: false,
            scenarios: false,
            format_cells: false,
            format_columns: false,
            format_rows: false,
            insert_columns: false,
            insert_rows: false,
            insert_hyperlinks: false,
            delete_columns: false,
            delete_rows: false,
            select_locked: true,
            select_unlocked: true,
            sort: false,
            auto_filter: false,
            pivot_tables: false,
            extra_attrs: vec![],
        }
    }
}

/// One sheet's protection element. `enabled` is the `sheet` attribute: the
/// element may exist with options while enforcement is off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SheetProtection {
    pub enabled: bool,
    pub options: SheetProtectionOptions,
    pub legacy_password: Option<u16>,
    pub modern_password: Option<(String, String, String, u32)>,
}

fn xml_bool(value: Option<&str>, default: bool) -> bool {
    match value.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        Some(v) if v.eq_ignore_ascii_case("true") => true,
        Some(v) if v.eq_ignore_ascii_case("false") => false,
        _ => default,
    }
}

/// The legacy SpreadsheetML sheet hash (not encryption): rotate-xor the
/// reversed UTF-16 code units, then length and the fixed 0xCE4B salt.
pub fn legacy_hash(password: &str) -> u16 {
    let mut digest = 0u16;
    let units: Vec<u16> = password.encode_utf16().collect();
    for unit in units.iter().rev() {
        digest = ((digest >> 14) & 1) | ((digest << 1) & 0x7FFF);
        digest ^= *unit;
    }
    digest = ((digest >> 14) & 1) | ((digest << 1) & 0x7FFF);
    digest ^= units.len() as u16;
    digest ^ 0xCE4B
}

fn utf16le(password: &str) -> Vec<u8> {
    password.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn digest_once(algorithm: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    let normalized = algorithm.trim().trim_start_matches(['S', 's', 'H', 'h', 'A', 'a']).trim_start_matches('-');
    match normalized {
        "1" => Some(Sha1::digest(bytes).to_vec()),
        "256" => Some(Sha256::digest(bytes).to_vec()),
        "384" => Some(Sha384::digest(bytes).to_vec()),
        "512" => Some(Sha512::digest(bytes).to_vec()),
        _ => None,
    }
}

/// Agile iterative OOXML protection hash: first H(salt + UTF-16LE
/// password), then H(previous hash + iteration as little-endian u32).
pub fn modern_hash(password: &str, algorithm: &str, salt_b64: &str, spin_count: u32) -> Option<String> {
    let salt = B64.decode(salt_b64).ok()?;
    let mut data = salt;
    data.extend(utf16le(password));
    let mut digest = digest_once(algorithm, &data)?;
    for iteration in 0..spin_count {
        let mut round = digest;
        round.extend(iteration.to_le_bytes());
        digest = digest_once(algorithm, &round)?;
    }
    Some(B64.encode(digest))
}

impl SheetProtection {
    pub fn active(&self) -> bool {
        self.enabled
    }

    pub fn verify_password(&self, password: &str) -> bool {
        if self.legacy_password.is_none() && self.modern_password.is_none() {
            return password.is_empty();
        }
        let legacy = self.legacy_password.is_some_and(|expected| legacy_hash(password) == expected);
        let modern = self.modern_password.as_ref().is_some_and(|(algorithm, hash, salt, spin)| {
            modern_hash(password, algorithm, salt, *spin).is_some_and(|actual| actual == *hash)
        });
        legacy || modern
    }

    /// Whether `op` may run on this protection state. Inactive protection
    /// permits everything.
    pub fn allows(&self, op: SheetProtectionOp) -> bool {
        if !self.active() {
            return true;
        }
        match op {
            SheetProtectionOp::EditLockedCell => false,
            SheetProtectionOp::FormatCells => self.options.format_cells,
            SheetProtectionOp::FormatColumns => self.options.format_columns,
            SheetProtectionOp::FormatRows => self.options.format_rows,
            SheetProtectionOp::InsertColumns => self.options.insert_columns,
            SheetProtectionOp::InsertRows => self.options.insert_rows,
            SheetProtectionOp::InsertHyperlinks => self.options.insert_hyperlinks,
            SheetProtectionOp::DeleteColumns => self.options.delete_columns,
            SheetProtectionOp::DeleteRows => self.options.delete_rows,
            SheetProtectionOp::SelectLockedCells => self.options.select_locked,
            SheetProtectionOp::SelectUnlockedCells => self.options.select_unlocked,
            SheetProtectionOp::Sort => self.options.sort,
            SheetProtectionOp::AutoFilter => self.options.auto_filter,
            SheetProtectionOp::PivotTables => self.options.pivot_tables,
            SheetProtectionOp::EditObjects => self.options.objects,
            SheetProtectionOp::EditScenarios => self.options.scenarios,
        }
    }

    pub fn parse(xml: &str) -> Option<SheetProtection> {
        let mut reader = Reader::from_str(xml);
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.local_name().as_ref() == b"sheetProtection" => {
                    let mut attrs = HashMap::new();
                    let mut extra = vec![];
                    for a in e.attributes().flatten() {
                        let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
                        let value = a.unescape_value().map(|v| v.into_owned()).unwrap_or_default();
                        attrs.insert(key.clone(), value.clone());
                        if !matches!(
                            key.as_str(),
                            "sheet" | "content" | "objects" | "scenarios" | "formatCells" | "formatColumns" | "formatRows" | "insertColumns" | "insertRows"
                                | "insertHyperlinks" | "deleteColumns" | "deleteRows" | "selectLockedCells" | "selectUnlockedCells" | "sort" | "autoFilter"
                                | "pivotTables" | "password" | "algorithmName" | "hashValue" | "saltValue" | "spinCount"
                        ) {
                            extra.push((key, value));
                        }
                    }
                    let get = |name: &str| attrs.get(name).map(String::as_str);
                    let legacy = get("password").and_then(|v| u16::from_str_radix(v, 16).ok());
                    let modern = match (get("algorithmName"), get("hashValue"), get("saltValue"), get("spinCount").and_then(|v| v.parse::<u32>().ok())) {
                        (Some(a), Some(h), Some(s), Some(spin)) => Some((a.to_string(), h.to_string(), s.to_string(), spin)),
                        _ => None,
                    };
                    let options = SheetProtectionOptions {
                        content: xml_bool(get("content"), false),
                        objects: !xml_bool(get("objects"), false),
                        scenarios: !xml_bool(get("scenarios"), false),
                        format_cells: !xml_bool(get("formatCells"), true),
                        format_columns: !xml_bool(get("formatColumns"), true),
                        format_rows: !xml_bool(get("formatRows"), true),
                        insert_columns: !xml_bool(get("insertColumns"), true),
                        insert_rows: !xml_bool(get("insertRows"), true),
                        insert_hyperlinks: !xml_bool(get("insertHyperlinks"), true),
                        delete_columns: !xml_bool(get("deleteColumns"), true),
                        delete_rows: !xml_bool(get("deleteRows"), true),
                        select_locked: !xml_bool(get("selectLockedCells"), false),
                        select_unlocked: !xml_bool(get("selectUnlockedCells"), false),
                        sort: !xml_bool(get("sort"), true),
                        auto_filter: !xml_bool(get("autoFilter"), true),
                        pivot_tables: !xml_bool(get("pivotTables"), true),
                        extra_attrs: extra,
                    };
                    return Some(SheetProtection { enabled: xml_bool(get("sheet"), false), options, legacy_password: legacy, modern_password: modern });
                }
                Ok(Event::Eof) | Err(_) => return None,
                _ => {}
            }
        }
    }

    pub fn xml(&self) -> Option<String> {
        if !self.enabled && self.legacy_password.is_none() && self.modern_password.is_none() && self.options == SheetProtectionOptions::default() {
            return None;
        }
        let mut attrs: Vec<(String, String)> = vec![];
        if let Some(hash) = self.legacy_password {
            attrs.push(("password".into(), format!("{hash:X}")));
        }
        if let Some((algorithm, hash, salt, spin)) = &self.modern_password {
            attrs.push(("algorithmName".into(), algorithm.clone()));
            attrs.push(("hashValue".into(), hash.clone()));
            attrs.push(("saltValue".into(), salt.clone()));
            attrs.push(("spinCount".into(), spin.to_string()));
        }
        if self.enabled {
            attrs.push(("sheet".into(), "1".into()));
        }
        if self.options.content {
            attrs.push(("content".into(), "1".into()));
        }
        if !self.options.objects {
            attrs.push(("objects".into(), "1".into()));
        }
        if !self.options.scenarios {
            attrs.push(("scenarios".into(), "1".into()));
        }
        for (name, allowed) in [
            ("formatCells", self.options.format_cells),
            ("formatColumns", self.options.format_columns),
            ("formatRows", self.options.format_rows),
            ("insertColumns", self.options.insert_columns),
            ("insertRows", self.options.insert_rows),
            ("insertHyperlinks", self.options.insert_hyperlinks),
            ("deleteColumns", self.options.delete_columns),
            ("deleteRows", self.options.delete_rows),
            ("sort", self.options.sort),
            ("autoFilter", self.options.auto_filter),
            ("pivotTables", self.options.pivot_tables),
        ] {
            if allowed {
                attrs.push((name.into(), "0".into()));
            }
        }
        if !self.options.select_locked {
            attrs.push(("selectLockedCells".into(), "1".into()));
        }
        if !self.options.select_unlocked {
            attrs.push(("selectUnlockedCells".into(), "1".into()));
        }
        attrs.extend(self.options.extra_attrs.clone());
        let body = attrs.into_iter().map(|(k, v)| format!(" {k}=\"{}\"", escape(&v))).collect::<String>();
        Some(format!("<sheetProtection{body}/>"))
    }
}

impl Workbook {
    pub fn sheet_protection(&self, sheet: u32) -> SheetProtection {
        let names = self.sheet_names();
        let Some(name) = names.get(sheet as usize) else { return SheetProtection::default() };
        self.protection.get(name).cloned().unwrap_or_default()
    }

    /// Change the protection element of `sheet`. A non-empty password uses
    /// the legacy hash because it is readable by both XLSX and BIFF writers.
    pub fn protect_sheet(&mut self, sheet: u32, password: &str, options: SheetProtectionOptions) -> Result<(), String> {
        let name = self.sheet_names().get(sheet as usize).cloned().ok_or_else(|| "invalid sheet".to_string())?;
        self.protection.insert(name, SheetProtection {
            enabled: true,
            options,
            legacy_password: (!password.is_empty()).then_some(legacy_hash(password)),
            modern_password: None,
        });
        Ok(())
    }

    /// Remove worksheet protection after checking `password` when the sheet
    /// has one. Returns false for a wrong password without changing anything.
    pub fn unprotect_sheet(&mut self, sheet: u32, password: &str) -> Result<bool, String> {
        let name = self.sheet_names().get(sheet as usize).cloned().ok_or_else(|| "invalid sheet".to_string())?;
        let current = self.protection.get(&name).cloned().unwrap_or_default();
        if !current.verify_password(password) {
            return Ok(false);
        }
        self.protection.remove(&name);
        Ok(true)
    }

    /// Whether `op` is allowed on `sheet`.
    pub fn sheet_allows(&self, sheet: u32, op: SheetProtectionOp) -> bool {
        self.sheet_protection(sheet).allows(op)
    }

    /// A cell's locked bit, resolved through IronCalc's effective style.
    pub fn cell_locked(&self, sheet: u32, row: i32, column: i32) -> bool {
        self.model.get_cell_style(sheet, row, column).map(|s| s.locked).unwrap_or(true)
    }

    /// Whether cell contents may be edited on a protected sheet.
    pub fn can_edit_cell(&self, sheet: u32, row: i32, column: i32) -> bool {
        !self.sheet_protection(sheet).active() || !self.cell_locked(sheet, row, column)
    }

    /// Formulas in hidden cells are not exposed in the formula bar while
    /// their sheet protection is active.
    pub fn formula_hidden(&self, sheet: u32, row: i32, column: i32) -> bool {
        self.sheet_protection(sheet).active() && self.model.get_cell_style(sheet, row, column).map(|s| s.hidden).unwrap_or(false)
    }

    /// Guard a rectangular write against locked cells. Very large writes are
    /// conservatively rejected because the default cell state is locked.
    pub(crate) fn ensure_range_editable(&self, sheet: u32, r1: i32, c1: i32, r2: i32, c2: i32) -> Result<(), String> {
        if !self.sheet_protection(sheet).active() {
            return Ok(());
        }
        let cells = (r2 - r1 + 1) as i64 * (c2 - c1 + 1) as i64;
        if cells > 200_000 {
            return Err("The sheet is protected; this change is not allowed".into());
        }
        for row in r1..=r2 {
            for column in c1..=c2 {
                if !self.can_edit_cell(sheet, row, column) {
                    return Err("The sheet is protected; this change is not allowed".into());
                }
            }
        }
        Ok(())
    }
}

/// Read every worksheet's protection element by workbook-order sheet name.
pub(crate) fn read(pkg: &Package) -> HashMap<String, SheetProtection> {
    let mut out = HashMap::new();
    let Some(main) = pkg.main_part() else { return out };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        if let Some(xml) = pkg.text(&part) && let Some(p) = SheetProtection::parse(&xml) {
            out.insert(name, p);
        }
    }
    out
}

/// Write each sheet's protection element in schema order. Unprotected sheets
/// have no element; protected ones replace whatever IronCalc or the original
/// package carried.
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(xml) = pkg.text(&part) else { continue };
        let frag = wb.protection.get(&name).and_then(SheetProtection::xml);
        let next = crate::preserve::set_child(&xml, "sheetProtection", crate::preserve::SHEET_ORDER, frag.as_deref());
        if next != xml {
            pkg.put(&part, next, None);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn legacy_hash_matches_ooxml_examples() {
        assert_eq!(legacy_hash("password"), 0x83AF);
        assert_eq!(legacy_hash("test"), 0xCBEB);
    }

    #[test]
    fn modern_hash_matches_agile_iteration() {
        let hash = modern_hash("password", "SHA-512", "MTIzNDU2Nzg5MDEyMzQ1Ng==", 3).unwrap();
        assert_eq!(hash, "PKx+uuKYqJUiyrxkLIT1aT7jwuReEm2LV6i+vcR1RJTqudX4EgSGNxw7fGW1hPttrJfoieEJnuGIaC05XMmFwg==");
        let p = SheetProtection { enabled: true, options: SheetProtectionOptions::default(), legacy_password: None, modern_password: Some(("SHA512".into(), hash, "MTIzNDU2Nzg5MDEyMzQ1Ng==".into(), 3)) };
        assert!(p.verify_password("password"));
        assert!(!p.verify_password("wrong"));
    }

    #[test]
    fn parses_inverted_permission_attributes() {
        let p = SheetProtection::parse(r#"<worksheet><sheetProtection password="83AF" sheet="1" objects="1" scenarios="1" formatCells="0" insertRows="0" selectLockedCells="1"/></worksheet>"#).unwrap();
        assert!(p.enabled);
        assert_eq!(p.legacy_password, Some(0x83AF));
        assert!(p.options.format_cells);
        assert!(p.options.insert_rows);
        assert!(!p.options.format_columns);
        assert!(!p.options.select_locked);
        assert!(!p.options.objects);
        assert!(p.verify_password("password"));
        assert!(!p.verify_password("wrong"));
    }

    #[test]
    fn serializes_ooxml_defaults_and_permissions() {
        let mut options = SheetProtectionOptions::default();
        options.format_cells = true;
        options.insert_rows = true;
        options.select_unlocked = false;
        let p = SheetProtection { enabled: true, options, legacy_password: Some(legacy_hash("password")), modern_password: None };
        let xml = p.xml().unwrap();
        assert!(xml.contains(r#"password="83AF""#));
        assert!(xml.contains(r#"sheet="1""#));
        assert!(xml.contains(r#"objects="1""#));
        assert!(xml.contains(r#"scenarios="1""#));
        assert!(xml.contains(r#"formatCells="0""#));
        assert!(xml.contains(r#"insertRows="0""#));
        assert!(xml.contains(r#"selectUnlockedCells="1""#));
        assert!(!xml.contains("formatColumns"));
        let back = SheetProtection::parse(&xml).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn permissions_and_password_protect_cells() {
        let mut wb = Workbook::new("protection");
        let area = crate::calc::expressions::types::Area { sheet: 0, row: 1, column: 1, width: 1, height: 1 };
        wb.model.update_range_style(&area, "protection.locked", "false").unwrap();
        wb.protect_sheet(0, "password", SheetProtectionOptions::default()).unwrap();
        assert!(wb.can_edit_cell(0, 1, 1));
        assert!(!wb.can_edit_cell(0, 1, 2));
        assert!(!wb.sheet_allows(0, SheetProtectionOp::InsertRows));
        assert!(wb.sheet_allows(0, SheetProtectionOp::SelectLockedCells));
        assert_eq!(wb.unprotect_sheet(0, "wrong"), Ok(false));
        assert!(!wb.can_edit_cell(0, 1, 2));
        assert_eq!(wb.unprotect_sheet(0, "password"), Ok(true));
        assert!(wb.can_edit_cell(0, 1, 2));
    }

    #[test]
    fn xlsx_roundtrip_keeps_sheet_and_cell_protection() {
        let mut wb = Workbook::new("protection roundtrip");
        wb.model.set_user_input(0, 1, 1, "=1+1").unwrap();
        let area = crate::calc::expressions::types::Area { sheet: 0, row: 1, column: 1, width: 1, height: 1 };
        wb.model.update_range_style(&area, "protection.locked", "false").unwrap();
        wb.model.update_range_style(&area, "protection.hidden", "true").unwrap();
        let mut options = SheetProtectionOptions::default();
        options.format_cells = true;
        options.insert_rows = true;
        options.select_locked = false;
        wb.protect_sheet(0, "test", options).unwrap();
        let bytes = wb.save(crate::FileKind::Xlsx).unwrap();
        let package = Package::read(&bytes).unwrap();
        let sheet_xml = package.text("xl/worksheets/sheet1.xml").unwrap();
        let protection_xml = sheet_xml.find("<sheetProtection").unwrap();
        assert!(sheet_xml[..protection_xml].contains("</sheetData>"), "sheetProtection belongs after sheetData");
        assert!(sheet_xml[protection_xml..].contains(r#"password="CBEB""#));
        assert!(sheet_xml[protection_xml..].contains(r#"formatCells="0""#));
        assert!(sheet_xml[protection_xml..].contains(r#"insertRows="0""#));
        assert!(sheet_xml[protection_xml..].contains(r#"selectLockedCells="1""#));
        let styles_xml = package.text("xl/styles.xml").unwrap();
        assert!(styles_xml.contains(r#"applyProtection="1""#), "{styles_xml}");
        assert!(styles_xml.contains(r#"<protection locked="0" hidden="1"/>"#), "{styles_xml}");

        let back = Workbook::open(&bytes, crate::FileKind::Xlsx, "reopened").unwrap();
        let protection = back.sheet_protection(0);
        assert!(protection.active());
        assert!(protection.verify_password("test"));
        assert!(protection.options.format_cells);
        assert!(protection.options.insert_rows);
        assert!(!protection.options.select_locked);
        assert!(!back.cell_locked(0, 1, 1));
        assert!(back.formula_hidden(0, 1, 1));
        assert!(back.cell_locked(0, 1, 2));
    }

    #[test]
    fn sort_permission_still_cannot_move_locked_cells() {
        let mut wb = Workbook::new("protected sort");
        wb.model.set_user_input(0, 1, 1, "b").unwrap();
        wb.model.set_user_input(0, 2, 1, "a").unwrap();
        let mut options = SheetProtectionOptions::default();
        options.sort = true;
        wb.protect_sheet(0, "", options).unwrap();
        assert!(wb.sort_rows(0, 1, 2, 1, 1, 1, false, false).is_err());
        wb.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 1, column: 1, width: 1, height: 2 }, "protection.locked", "false").unwrap();
        assert!(wb.sort_rows(0, 1, 2, 1, 1, 1, false, false).is_ok());
        assert_eq!(wb.model.get_cell_content(0, 1, 1).unwrap(), "a");
    }

    #[test]
    fn fill_checks_only_the_cells_it_writes() {
        let mut wb = Workbook::new("protected fill");
        wb.model.set_user_input(0, 1, 1, "seed").unwrap();
        wb.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 2, column: 1, width: 1, height: 2 }, "protection.locked", "false").unwrap();
        wb.protect_sheet(0, "", SheetProtectionOptions::default()).unwrap();
        wb.select((1, 1), (1, 1));
        assert!(wb.fill_to(3, 1).is_ok(), "a locked source may be copied into unlocked targets");
        assert_eq!(wb.model.get_cell_content(0, 2, 1).unwrap(), "seed");

        let mut blocked = Workbook::new("protected fill blocked");
        blocked.model.set_user_input(0, 1, 1, "seed").unwrap();
        blocked.protect_sheet(0, "", SheetProtectionOptions::default()).unwrap();
        blocked.select((1, 1), (1, 1));
        assert!(blocked.fill_to(2, 1).is_err());
        assert!(blocked.model.get_cell_content(0, 2, 1).is_err() || blocked.model.get_cell_content(0, 2, 1).unwrap().is_empty());
    }

    #[test]
    fn paste_checks_the_full_target_and_cut_source() {
        let mut wb = Workbook::new("protected paste");
        wb.model.set_user_input(0, 1, 1, "one").unwrap();
        wb.model.set_user_input(0, 2, 1, "two").unwrap();
        wb.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 1, column: 2, width: 1, height: 1 }, "protection.locked", "false").unwrap();
        wb.protect_sheet(0, "", SheetProtectionOptions::default()).unwrap();
        wb.select((1, 1), (2, 1));
        let clip = wb.copy().unwrap();
        wb.select((1, 2), (1, 2));
        assert!(wb.paste(Some(&clip), &clip.csv, false).is_err(), "two-row paste may not overlap locked B2");
        assert!(wb.model.get_cell_content(0, 1, 2).is_err() || wb.model.get_cell_content(0, 1, 2).unwrap().is_empty());
        wb.model.update_range_style(&crate::calc::expressions::types::Area { sheet: 0, row: 2, column: 2, width: 1, height: 1 }, "protection.locked", "false").unwrap();
        assert!(wb.paste(Some(&clip), &clip.csv, false).is_ok());
        assert_eq!(wb.model.get_cell_content(0, 1, 2).unwrap(), "one");
        assert!(wb.paste(Some(&clip), &clip.csv, true).is_err(), "cut may not clear locked source cells");
    }

    #[test]
    fn xlsxwriter_protection_fixture_imports_excel_semantics() {
        let bytes = include_bytes!("../tests/fixtures/xlsxwriter-sheet-protection.xlsx");
        let wb = Workbook::open(bytes, crate::FileKind::Xlsx, "xlsxwriter sheet protection").unwrap();
        let protection = wb.sheet_protection(0);
        assert!(protection.active());
        assert!(protection.verify_password("password"));
        assert!(protection.options.format_cells);
        assert!(protection.options.insert_rows);
        assert!(!protection.options.format_columns);
        assert!(!protection.options.select_locked);
        assert!(protection.options.select_unlocked);
        assert!(wb.cell_locked(0, 1, 1));
        assert!(!wb.cell_locked(0, 1, 2));
        assert!(wb.formula_hidden(0, 1, 3));
        assert!(!wb.can_edit_cell(0, 1, 1));
        assert!(wb.can_edit_cell(0, 1, 2));
    }

    #[test]
    fn exceljs_modern_protection_fixture_imports_ooxml_semantics() {
        let bytes = include_bytes!("../tests/fixtures/exceljs-sheet-protection.xlsx");
        let wb = Workbook::open(bytes, crate::FileKind::Xlsx, "exceljs sheet protection").unwrap();
        let protection = wb.sheet_protection(0);
        assert!(protection.active());
        assert!(protection.modern_password.is_some());
        assert!(protection.verify_password("password"));
        assert!(!protection.verify_password("wrong"));
        assert!(protection.options.format_cells);
        assert!(protection.options.insert_rows);
        assert!(!protection.options.select_locked);
        assert!(wb.cell_locked(0, 1, 1));
        assert!(!wb.cell_locked(0, 1, 2));
        assert!(wb.formula_hidden(0, 1, 3));
        let roundtrip = wb.save(crate::FileKind::Xlsx).unwrap();
        let wb = Workbook::open(&roundtrip, crate::FileKind::Xlsx, "exceljs sheet protection roundtrip").unwrap();
        assert!(wb.sheet_protection(0).verify_password("password"));
        assert!(!wb.cell_locked(0, 1, 2));
        assert!(wb.formula_hidden(0, 1, 3));
    }

    #[test]
    fn xlwt_protection_fixture_imports_biff_semantics() {
        let bytes = include_bytes!("../tests/fixtures/xlwt-sheet-protection.xls");
        let wb = Workbook::open(bytes, crate::FileKind::Xls, "xlwt sheet protection").unwrap();
        let protection = wb.sheet_protection(0);
        assert!(protection.active());
        assert!(protection.verify_password("password"));
        assert!(!protection.options.objects);
        assert!(!protection.options.scenarios);
        assert!(wb.cell_locked(0, 1, 1));
        assert!(!wb.cell_locked(0, 1, 2));
        assert!(wb.formula_hidden(0, 1, 3));
    }

    #[test]
    fn xls_roundtrip_keeps_biff_sheet_and_cell_protection() {
        let mut wb = Workbook::new("xls protection roundtrip");
        wb.model.set_user_input(0, 1, 1, "=1+1").unwrap();
        let area = crate::calc::expressions::types::Area { sheet: 0, row: 1, column: 1, width: 1, height: 1 };
        wb.model.update_range_style(&area, "protection.locked", "false").unwrap();
        wb.model.update_range_style(&area, "protection.hidden", "true").unwrap();
        wb.protect_sheet(0, "test", SheetProtectionOptions::default()).unwrap();
        let bytes = wb.save(crate::FileKind::Xls).unwrap();
        let back = Workbook::open(&bytes, crate::FileKind::Xls, "reopened xls").unwrap();
        let protection = back.sheet_protection(0);
        assert!(protection.active());
        assert!(protection.verify_password("test"));
        assert!(!back.cell_locked(0, 1, 1));
        assert!(back.formula_hidden(0, 1, 1));
        assert!(back.cell_locked(0, 1, 2));
    }
}
