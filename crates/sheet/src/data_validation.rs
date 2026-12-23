//! Worksheet `<dataValidations>`: IronCalc does not model them, so the
//! workbook keeps a per-sheet copy, validates typed input in the view, and
//! writes edited sheets back into the OOXML package. Untouched sheets keep
//! the original XML through the preservation merge.

use crate::{LANG, UserModel, Workbook, column_name, validation::string_literal};
use crate::calc::cell::CellValue;
use pureoffice_opc::{Package, esc};
use quick_xml::{Reader, Writer};
use quick_xml::events::Event;
use std::collections::HashSet;

const MAX_ROW: i32 = 1_048_576;
const MAX_COLUMN: i32 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DvKind {
    Any,
    Whole,
    Decimal,
    List,
    Date,
    Time,
    TextLength,
    Custom,
}

impl DvKind {
    fn xml(self) -> Option<&'static str> {
        match self {
            Self::Any => None,
            Self::Whole => Some("whole"),
            Self::Decimal => Some("decimal"),
            Self::List => Some("list"),
            Self::Date => Some("date"),
            Self::Time => Some("time"),
            Self::TextLength => Some("textLength"),
            Self::Custom => Some("custom"),
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "whole" => Self::Whole,
            "decimal" => Self::Decimal,
            "list" => Self::List,
            "date" => Self::Date,
            "time" => Self::Time,
            "textLength" => Self::TextLength,
            "custom" => Self::Custom,
            _ => Self::Any,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DvOperator {
    Between,
    NotBetween,
    Equal,
    NotEqual,
    GreaterThan,
    LessThan,
    GreaterThanOrEqual,
    LessThanOrEqual,
}

impl DvOperator {
    pub fn xml(self) -> &'static str {
        match self {
            Self::Between => "between",
            Self::NotBetween => "notBetween",
            Self::Equal => "equal",
            Self::NotEqual => "notEqual",
            Self::GreaterThan => "greaterThan",
            Self::LessThan => "lessThan",
            Self::GreaterThanOrEqual => "greaterThanOrEqual",
            Self::LessThanOrEqual => "lessThanOrEqual",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "notBetween" => Self::NotBetween,
            "equal" => Self::Equal,
            "notEqual" => Self::NotEqual,
            "greaterThan" => Self::GreaterThan,
            "lessThan" => Self::LessThan,
            "greaterThanOrEqual" => Self::GreaterThanOrEqual,
            "lessThanOrEqual" => Self::LessThanOrEqual,
            _ => Self::Between,
        }
    }
    pub fn needs_two(self) -> bool {
        matches!(self, Self::Between | Self::NotBetween)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DvErrorStyle {
    Stop,
    Warning,
    Information,
}

impl DvErrorStyle {
    fn xml(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Warning => "warning",
            Self::Information => "information",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "warning" => Self::Warning,
            "information" => Self::Information,
            _ => Self::Stop,
        }
    }
}

/// One standard OOXML data-validation rule. `sqref` is kept as the sheet's
/// space-separated reference list; editing uses ordinary A1 rectangles.
/// `in_cell_dropdown` is the user-facing Excel semantics. OOXML's confusing
/// `showDropDown="1"` means the opposite (suppress the dropdown), and `write`
/// performs that inversion.
#[derive(Clone, Debug, PartialEq)]
pub struct DataValidation {
    pub sqref: String,
    pub kind: DvKind,
    pub operator: DvOperator,
    pub formula1: Option<String>,
    pub formula2: Option<String>,
    pub allow_blank: bool,
    pub in_cell_dropdown: bool,
    pub show_input: bool,
    pub prompt_title: String,
    pub prompt: String,
    pub show_error: bool,
    pub error_style: DvErrorStyle,
    pub error_title: String,
    pub error: String,
}

impl DataValidation {
    /// The rule's formulas name the sheet `old` as `new`; whether any did.
    pub(crate) fn rename_sheet(&mut self, old: &str, new: &str) -> bool {
        let mut changed = false;
        for slot in [&mut self.formula1, &mut self.formula2] {
            if let Some(next) = slot.as_deref().and_then(|f| renamed_sheet_references(f, old, new)) { *slot = Some(next); changed = true; }
        }
        changed
    }
}

impl Default for DataValidation {
    fn default() -> Self {
        Self {
            sqref: String::new(),
            kind: DvKind::Any,
            operator: DvOperator::Between,
            formula1: None,
            formula2: None,
            allow_blank: false,
            in_cell_dropdown: true,
            show_input: false,
            prompt_title: String::new(),
            prompt: String::new(),
            show_error: false,
            error_style: DvErrorStyle::Stop,
            error_title: String::new(),
            error: String::new(),
        }
    }
}

fn bool_text(s: &str) -> bool {
    matches!(s, "1" | "true" | "TRUE")
}

fn parse_validation_attrs(e: &quick_xml::events::BytesStart<'_>, dv: &mut DataValidation) {
    for a in e.attributes().flatten() {
        let value = a.unescape_value().map(|v| v.into_owned()).unwrap_or_default();
        match a.key.local_name().as_ref() {
            b"type" => dv.kind = DvKind::parse(&value),
            b"operator" => dv.operator = DvOperator::parse(&value),
            b"sqref" => dv.sqref = value,
            b"allowBlank" => dv.allow_blank = bool_text(&value),
            // Yes, really inverted in the OOXML attribute.
            b"showDropDown" => dv.in_cell_dropdown = !bool_text(&value),
            b"showInputMessage" => dv.show_input = bool_text(&value),
            b"promptTitle" => dv.prompt_title = value,
            b"prompt" => dv.prompt = value,
            b"showErrorMessage" => dv.show_error = bool_text(&value),
            b"errorStyle" => dv.error_style = DvErrorStyle::parse(&value),
            b"errorTitle" => dv.error_title = value,
            b"error" => dv.error = value,
            _ => {}
        }
    }
}

/// All standard `<dataValidation>` children of a worksheet part.
pub fn parse(xml: &str) -> Vec<DataValidation> {
    let mut r = Reader::from_str(xml);
    let mut rules = vec![];
    let mut current: Option<DataValidation> = None;
    let mut formula = 0usize;
    let mut in_sqref = false;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) if e.local_name().as_ref() == b"dataValidation" => {
                let mut dv = DataValidation::default();
                parse_validation_attrs(&e, &mut dv);
                current = Some(dv);
            }
            Ok(Event::Empty(e)) if e.local_name().as_ref() == b"dataValidation" => {
                let mut dv = DataValidation::default();
                parse_validation_attrs(&e, &mut dv);
                if !dv.sqref.is_empty() { rules.push(dv); }
            }
            Ok(Event::Start(e)) if current.is_some() && e.local_name().as_ref() == b"sqref" => in_sqref = true,
            Ok(Event::Start(e)) if current.is_some() && e.local_name().as_ref() == b"formula1" => formula = 1,
            Ok(Event::Start(e)) if current.is_some() && e.local_name().as_ref() == b"formula2" => formula = 2,
            Ok(Event::Text(t)) if in_sqref => {
                if let Ok(text) = t.unescape() && let Some(dv)=current.as_mut() {
                    if !dv.sqref.is_empty() && !text.trim().is_empty() { dv.sqref.push(' '); }
                    dv.sqref.push_str(text.trim());
                }
            }
            Ok(Event::Text(t)) if formula != 0 => {
                if let Ok(text) = t.unescape() {
                    let dv = current.as_mut().expect("formula outside validation");
                    let slot = if formula == 1 { &mut dv.formula1 } else { &mut dv.formula2 };
                    slot.get_or_insert_with(String::new).push_str(&text);
                }
            }
            Ok(Event::End(e)) if e.local_name().as_ref() == b"sqref" => in_sqref = false,
            Ok(Event::End(e)) if e.local_name().as_ref() == b"formula1" && formula == 1 => formula = 0,
            Ok(Event::End(e)) if e.local_name().as_ref() == b"formula2" && formula == 2 => formula = 0,
            Ok(Event::End(e)) if e.local_name().as_ref() == b"dataValidation" => {
                if let Some(dv) = current.take() && !dv.sqref.is_empty() { rules.push(dv); }
                formula = 0;
                in_sqref = false;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    rules
}

fn xml_bool(name: &str, on: bool) -> String {
    if on { format!(" {name}=\"1\"") } else { String::new() }
}

fn xml_text(name: &str, value: &str) -> String {
    if value.is_empty() { String::new() } else { format!(" {name}=\"{}\"", esc(value)) }
}

fn formula_xml(name: &str, value: Option<&str>) -> String {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else { return String::new() };
    let body = value.trim().strip_prefix('=').unwrap_or(value.trim());
    format!("<{name}>{}</{name}>", esc(body))
}

pub fn one_xml(rule: &DataValidation) -> String {
    let mut s = String::from("<dataValidation");
    if let Some(kind) = rule.kind.xml() { s.push_str(&format!(" type=\"{kind}\"")); }
    if rule.operator != DvOperator::Between { s.push_str(&format!(" operator=\"{}\"", rule.operator.xml())); }
    s.push_str(&xml_bool("allowBlank", rule.allow_blank));
    // Inverted by spec: the attribute suppresses the in-cell dropdown.
    s.push_str(&xml_bool("showDropDown", !rule.in_cell_dropdown));
    s.push_str(&xml_bool("showInputMessage", rule.show_input));
    s.push_str(&xml_text("promptTitle", &rule.prompt_title));
    s.push_str(&xml_text("prompt", &rule.prompt));
    s.push_str(&xml_bool("showErrorMessage", rule.show_error));
    if rule.error_style != DvErrorStyle::Stop { s.push_str(&format!(" errorStyle=\"{}\"", rule.error_style.xml())); }
    s.push_str(&xml_text("errorTitle", &rule.error_title));
    s.push_str(&xml_text("error", &rule.error));
    s.push_str(&format!(" sqref=\"{}\"", esc(&rule.sqref)));
    s.push('>');
    s.push_str(&formula_xml("formula1", rule.formula1.as_deref()));
    s.push_str(&formula_xml("formula2", rule.formula2.as_deref()));
    s.push_str("</dataValidation>");
    s
}

pub fn to_xml(rules: &[DataValidation]) -> Option<String> {
    if rules.is_empty() { return None; }
    let mut s = format!("<dataValidations count=\"{}\">", rules.len());
    for rule in rules { s.push_str(&one_xml(rule)); }
    s.push_str("</dataValidations>");
    Some(s)
}

/// Excel 2010 writes some list validations as x14 extensions. Those rules
/// are parsed into the editable model; once the sheet is rewritten they are
/// saved as standard validations, so the extension copy must not survive and
/// duplicate them. Other extension content is left alone.
fn strip_extended_validations(xml: &str) -> String {
    if !xml.contains("dataValidations") { return xml.to_string(); }
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::new());
    let mut ext_depth = 0usize;
    let mut skip_depth = 0usize;
    loop {
        let event = reader.read_event();
        if matches!(event, Ok(Event::Eof) | Err(_)) { break; }
        let event = event.expect("checked above");
        if skip_depth > 0 {
            match &event {
                Event::Start(_) => skip_depth += 1,
                Event::End(_) => skip_depth -= 1,
                _ => {}
            }
            continue;
        }
        let extended_container = match &event {
            Event::Start(e) | Event::Empty(e) => e.local_name().as_ref() == b"dataValidations" && ext_depth > 0,
            _ => false,
        };
        if extended_container {
            if matches!(event, Event::Start(_)) { skip_depth = 1; }
            continue;
        }
        match &event {
            Event::Start(e) if e.local_name().as_ref() == b"extLst" => ext_depth += 1,
            Event::End(e) if e.local_name().as_ref() == b"extLst" => ext_depth = ext_depth.saturating_sub(1),
            _ => {}
        }
        if writer.write_event(event).is_err() { return xml.to_string(); }
    }
    String::from_utf8(writer.into_inner()).unwrap_or_else(|_| xml.to_string())
}

/// Replace `<dataValidations>` only on sheets whose editable copy changed;
/// untouched foreign sheets keep the exact XML preserved by `merge`.
pub fn apply(pkg: &mut Package, wb: &Workbook) {
    if wb.validation_dirty.is_empty() { return; }
    let Some(main) = pkg.main_part() else { return; };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        if !wb.validation_dirty.contains(&name) { continue; }
        let Some(xml) = pkg.text(&part) else { continue; };
        let rules = wb.validations.get(&name).cloned().unwrap_or_default();
        let frag = to_xml(&rules);
        let xml = strip_extended_validations(&xml);
        let xml = crate::preserve::set_child(&xml, "dataValidations", crate::preserve::SHEET_ORDER, frag.as_deref());
        pkg.put(&part, xml, None);
    }
}

fn col_number(s: &str) -> Option<i32> {
    if s.is_empty() || s.len() > 3 || !s.bytes().all(|b| b.is_ascii_uppercase()) { return None; }
    let mut n = 0i32;
    for b in s.bytes() { n = n * 26 + (b - b'A' + 1) as i32; }
    (1..=16384).contains(&n).then_some(n)
}

/// Parse one sqref token. Ordinary A1 rectangles are exact; whole-column
/// (`A:C`) and whole-row (`1:3`) references get the sheet's outer bounds.
fn ref_token(token: &str) -> Option<(i32, i32, i32, i32)> {
    let token = token.trim().replace('$', "").to_ascii_uppercase();
    if token.is_empty() || token.contains('!') { return None; }
    // ref_range also takes a bare row number as a column-0 cell: only real cells count.
    if let Some(range) = crate::autofilter::ref_range(&token) && range.0 >= 1 && range.1 >= 1 && range.2 <= MAX_ROW && range.3 <= MAX_COLUMN { return Some(range); }
    let (a, b) = token.split_once(':')?;
    if col_number(a).is_some() && col_number(b).is_some() {
        let (c1, c2) = (col_number(a)?, col_number(b)?);
        return Some((1, c1.min(c2), 1_048_576, c1.max(c2)));
    }
    if let (Ok(r1), Ok(r2)) = (a.parse::<i32>(), b.parse::<i32>()) && (1..=1_048_576).contains(&r1) && (1..=1_048_576).contains(&r2) {
        return Some((r1.min(r2), 1, r1.max(r2), 16384));
    }
    None
}

pub fn sqref_ranges(sqref: &str) -> Vec<(i32, i32, i32, i32)> {
    sqref.split_whitespace().filter_map(ref_token).collect()
}

fn overlaps(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 <= b.2 && a.2 >= b.0 && a.1 <= b.3 && a.3 >= b.1
}

fn selection_sqref(range: (i32, i32, i32, i32)) -> String {
    let (r1, c1, r2, c2) = range;
    if (r1, c1) == (r2, c2) { format!("{}{}", column_name(c1), r1) } else { format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2) }
}

fn number(value: &CellValue) -> Option<f64> {
    match value {
        CellValue::Number(n) if n.is_finite() => Some(*n),
        CellValue::Boolean(b) => Some(if *b { 1. } else { 0. }),
        _ => None,
    }
}

fn display_string(value: &CellValue) -> String {
    match value {
        CellValue::None => String::new(),
        CellValue::String(s) => s.clone(),
        CellValue::Number(n) => {
            if n.fract() == 0. { format!("{n:.0}") } else { format!("{n}") }
        }
        CellValue::Boolean(b) => b.to_string().to_uppercase(),
    }
}

fn same_value(a: &CellValue, b: &CellValue) -> bool {
    match (a, b) {
        (CellValue::Number(x), CellValue::Number(y)) => (x - y).abs() <= f64::EPSILON,
        (CellValue::Boolean(x), CellValue::Boolean(y)) => x == y,
        _ => display_string(a).eq_ignore_ascii_case(&display_string(b)),
    }
}

fn compare(op: DvOperator, value: f64, first: f64, second: Option<f64>) -> bool {
    match op {
        DvOperator::Between => second.is_some_and(|s| value >= first && value <= s),
        DvOperator::NotBetween => second.is_some_and(|s| !(value >= first && value <= s)),
        DvOperator::Equal => value == first,
        DvOperator::NotEqual => value != first,
        DvOperator::GreaterThan => value > first,
        DvOperator::LessThan => value < first,
        DvOperator::GreaterThanOrEqual => value >= first,
        DvOperator::LessThanOrEqual => value <= first,
    }
}

/// Characters that end an unquoted sheet name before `!`.
fn delimiter(c: u8) -> bool {
    matches!(c, b'=' | b'+' | b'-' | b'*' | b'/' | b'^' | b'&' | b'(' | b')' | b'<' | b'>' | b',' | b';' | b':' | b'%' | b'{' | b'}' | b'[' | b']' | b' ' | b'\t' | b'\r' | b'\n')
}

/// Rename sheet references in a validation formula, whether the formula is
/// only a list source (`Sheet!A1:A4`) or a larger custom expression. String
/// literals are untouched; replacements are always quoted, which is valid for
/// every sheet name and handles spaces/apostrophes uniformly.
pub(crate) fn renamed_sheet_references(formula: &str, old_name: &str, new_name: &str) -> Option<String> {
    let b = formula.as_bytes();
    let escaped = new_name.replace('\'', "''");
    let replacement = format!("'{escaped}'");
    let mut out = Vec::with_capacity(formula.len() + replacement.len());
    let (mut i, mut in_str) = (0, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == b'"' {
                in_str = b.get(i + 1) == Some(&b'"');
                if in_str { out.push(b'"'); i += 1; }
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == b'\'' {
            let mut decoded = Vec::new();
            let mut j = i + 1;
            let mut close = None;
            while j < b.len() {
                if b[j] == b'\'' {
                    if b.get(j + 1) == Some(&b'\'') {
                        decoded.push(b'\'');
                        j += 2;
                    } else {
                        close = Some(j);
                        break;
                    }
                } else {
                    decoded.push(b[j]);
                    j += 1;
                }
            }
            if let Some(close) = close && b.get(close + 1) == Some(&b'!') && std::str::from_utf8(&decoded).is_ok_and(|sheet| sheet.eq_ignore_ascii_case(old_name)) {
                out.extend_from_slice(replacement.as_bytes());
                i = close + 1;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        if c == b'!' {
            let mut start = out.len();
            while start > 0 && !delimiter(out[start - 1]) { start -= 1; }
            if start < out.len() && out.get(start.wrapping_sub(1)).is_none_or(|c| *c != b']') && std::str::from_utf8(&out[start..]).is_ok_and(|sheet| sheet.eq_ignore_ascii_case(old_name)) {
                out.truncate(start);
                out.extend_from_slice(replacement.as_bytes());
            }
            out.push(c);
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    let renamed = String::from_utf8(out).unwrap_or_else(|_| formula.to_string());
    (renamed != formula).then_some(renamed)
}

fn split_sheet_reference(text: &str) -> (Option<String>, &str) {
    let text = text.trim().strip_prefix('=').unwrap_or(text.trim());
    if let Some(rest) = text.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            if ch != '\'' { out.push(ch); continue; }
            if matches!(chars.peek(), Some((_, '\''))) {
                chars.next();
                out.push('\'');
                continue;
            }
            if matches!(chars.peek(), Some((_, '!'))) {
                chars.next();
                return (Some(out), &rest[i + 2..]);
            }
            return (None, text);
        }
        return (None, text);
    }
    if let Some((sheet, reference)) = text.split_once('!') {
        return (Some(sheet.to_string()), reference);
    }
    (None, text)
}

fn list_reference(text: &str, current_sheet: u32, wb: &Workbook) -> Option<(u32, (i32, i32, i32, i32))> {
    let (sheet, reference) = split_sheet_reference(text);
    let names = wb.sheet_names();
    let sheet = match sheet {
        Some(name) => names.iter().position(|n| n.eq_ignore_ascii_case(&name))? as u32,
        None => current_sheet,
    };
    if let Some(range) = ref_token(reference) { return Some((sheet, range)); }
    if sheet == current_sheet {
        let input = reference.trim().strip_prefix('=').unwrap_or(reference.trim());
        let equal = |n:&(String, Option<u32>, String)| n.0.eq_ignore_ascii_case(input);
        let found = wb.defined_names().into_iter().filter(equal).find(|n| n.1 == Some(current_sheet)).or_else(|| wb.defined_names().into_iter().filter(equal).find(|n| n.1.is_none()));
        if let Some((_, scope, formula)) = found && let Ok(range) = wb.name_range(&formula, scope.unwrap_or(0)) {
            return Some((range.sheet, (range.first.0, range.first.1, range.last.0, range.last.1)));
        }
    }
    None
}

fn inline_list(text: &str) -> Option<Vec<String>> {
    let text = text.trim().strip_prefix('=').unwrap_or(text.trim());
    if !string_literal(text) { return None; }
    let inner = text.strip_prefix('"')?.strip_suffix('"')?.replace("\"\"", "\"");
    Some(inner.split(',').map(str::to_string).collect())
}

/// A rule formula written for `anchor`, evaluated as if it were in `cell`
/// while that cell holds the proposed value: relative references and
/// ROW()/COLUMN() follow the validated cell.
fn eval_at(model: &mut UserModel<'_>, sheet: u32, anchor: (i32, i32), cell: (i32, i32), formula: Option<&str>) -> Option<CellValue> {
    model.evaluate_formula_at(formula?, sheet, anchor, cell)
}

/// Parse an ISO-style calendar date (`yyyy-mm-dd` or `yyyy/m/d`, with one-
/// or two-digit month/day) into an Excel 1900-system serial.
pub fn date_serial_input(text: &str) -> Option<i32> {
    let text=text.trim();
    let separator=if text.contains('-') {'-'} else if text.contains('/') {'/'} else {return None};
    let parts:Vec<_>=text.split(separator).collect();
    if parts.len()!=3||parts[0].len()!=4||!(1..=2).contains(&parts[1].len())||!(1..=2).contains(&parts[2].len())||!parts.iter().all(|part|part.bytes().all(|b|b.is_ascii_digit())) {return None;}
    let normalized=format!("{}-{:0>2}-{:0>2}",parts[0],parts[1],parts[2]);
    crate::pivot::date_serial_from_iso(&normalized)
}

/// Parse a user-entered clock time into the fraction-of-day serial Excel
/// stores. Date parsing itself is already handled by IronCalc's formatted
/// number parser for ISO dates, but plain times are not.
pub fn time_serial_input(text: &str) -> Option<f64> {
    let normalized=text.trim().to_ascii_lowercase().replace('：',":");
    let (body,meridiem)=if let Some(body)=normalized.strip_suffix("am") {(body.trim_end(),Some(0))} else if let Some(body)=normalized.strip_suffix("pm") {(body.trim_end(),Some(12))} else {(normalized.as_str(),None)};
    let parts:Vec<_>=body.split(':').map(str::trim).collect();
    if !(2..=3).contains(&parts.len())||parts.iter().any(|part|part.is_empty()||part.len()>2||!part.bytes().all(|b|b.is_ascii_digit())) {return None;}
    let mut hours=parts[0].parse::<u32>().ok()?;
    let minutes=parts[1].parse::<u32>().ok()?;
    let seconds=if parts.len()==3 {parts[2].parse::<u32>().ok()?} else {0};
    if minutes>59||seconds>59{return None;}
    if let Some(offset)=meridiem {
        if !(1..=12).contains(&hours){return None;}
        hours=if hours==12 {offset} else {hours+offset};
    } else if hours>23 {return None;}
    Some(f64::from(hours*3600+minutes*60+seconds)/86_400.)
}

fn validation_message(rule: &DataValidation) -> String {
    let message = if rule.error.is_empty() { "The value does not match the data validation rule".to_string() } else { rule.error.clone() };
    if rule.error_title.is_empty() { message } else { format!("{}: {message}", rule.error_title) }
}

fn range_reference(range: (i32, i32, i32, i32)) -> String {
    let (r1, c1, r2, c2) = range;
    if (r1, c1) == (r2, c2) { format!("{}{}", column_name(c1), r1) } else { format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2) }
}

fn delete_axis(start: i32, end: i32, at: i32, count: i32) -> Option<(i32, i32)> {
    if end < at { return Some((start, end)); }
    if start >= at + count { return Some((start - count, end - count)); }
    let before = start < at;
    let after = end >= at + count;
    if !before && !after { return None; }
    let new_start = if before { start } else { at };
    let new_end = if after { end - count } else { at - 1 };
    (new_start <= new_end).then_some((new_start, new_end))
}

/// One row/column insertion or deletion on a sheet.
#[derive(Clone, Copy)]
pub(crate) struct Shift { pub(crate) rows: bool, pub(crate) at: i32, pub(crate) count: i32, pub(crate) insert: bool }

impl Shift {
    fn max(self) -> i32 { if self.rows { MAX_ROW } else { MAX_COLUMN } }

    /// A row/column number afterwards; `None` once deleted or pushed off the sheet.
    fn pos(self, pos: i32) -> Option<i32> {
        let moved = if pos < self.at { pos } else if self.insert { pos + self.count } else if pos < self.at + self.count { return None } else { pos - self.count };
        (moved <= self.max()).then_some(moved)
    }

    /// A span afterwards. A span over the whole axis stays whole (a validated
    /// column keeps covering the column); otherwise insertions inside widen
    /// it, deletions shrink it, and a tail pushed past the sheet edge is cut.
    fn span(self, start: i32, end: i32) -> Option<(i32, i32)> {
        if start <= 1 && end >= self.max() { return Some((start, end)); }
        let (start, end) = if !self.insert { delete_axis(start, end, self.at, self.count)? } else if end < self.at { (start, end) } else if start >= self.at { (start + self.count, end + self.count) } else { (start, end + self.count) };
        (start <= self.max()).then_some((start, end.min(self.max())))
    }

    /// Where a row/column number afterwards was before; `None` if inserted.
    fn origin(self, pos: i32) -> Option<i32> {
        if pos < self.at { Some(pos) } else if !self.insert { Some(pos + self.count).filter(|p| *p <= self.max()) } else if pos >= self.at + self.count { Some(pos - self.count) } else { None }
    }

    fn cell(self, (row, column): (i32, i32)) -> Option<(i32, i32)> {
        if self.rows { self.pos(row).map(|r| (r, column)) } else { self.pos(column).map(|c| (row, c)) }
    }

    fn cell_origin(self, (row, column): (i32, i32)) -> Option<(i32, i32)> {
        if self.rows { self.origin(row).map(|r| (r, column)) } else { self.origin(column).map(|c| (row, c)) }
    }

    pub(crate) fn range(self, (r1, c1, r2, c2): (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
        if self.rows { self.span(r1, r2).map(|(a, b)| (a, c1, b, c2)) } else { self.span(c1, c2).map(|(a, b)| (r1, a, r2, b)) }
    }
}

fn adjust_sqref(sqref: &str, shift: Shift) -> String {
    sqref.split_whitespace().filter_map(|token| match ref_token(token) {
        Some(range) => shift.range(range).map(range_reference),
        None => Some(token.to_string()),
    }).collect::<Vec<_>>().join(" ")
}

fn intersect_range(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (r1, c1, r2, c2) = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3));
    (r1 <= r2 && c1 <= c2).then_some((r1, c1, r2, c2))
}

fn subtract_range(range: (i32, i32, i32, i32), cut: (i32, i32, i32, i32)) -> Vec<(i32, i32, i32, i32)> {
    let Some(hit) = intersect_range(range, cut) else { return vec![range]; };
    let mut out = vec![];
    if range.0 < hit.0 { out.push((range.0, range.1, hit.0 - 1, range.3)); }
    if hit.2 < range.2 { out.push((hit.2 + 1, range.1, range.2, range.3)); }
    if range.1 < hit.1 { out.push((hit.0, range.1, hit.2, hit.1 - 1)); }
    if hit.3 < range.3 { out.push((hit.0, hit.3 + 1, hit.2, range.3)); }
    out
}

fn subtract_sqref(sqref: &str, cut: (i32, i32, i32, i32)) -> String {
    sqref.split_whitespace().flat_map(|token| {
        let Some(range) = ref_token(token) else { return vec![token.to_string()]; };
        subtract_range(range, cut).into_iter().map(range_reference).collect()
    }).collect::<Vec<_>>().join(" ")
}

fn subtract_sqref_many(sqref: &str, cuts: &str) -> String {
    sqref_ranges(cuts).into_iter().fold(sqref.to_string(), |sqref, cut| subtract_sqref(&sqref, cut))
}

/// One side of an A1 reference: a cell `$A$1`, or a bare column `$A` of a
/// column range. `end` is the index just past it.
#[derive(Clone, Copy)]
struct RefPart { abs_c: bool, col: i32, abs_r: bool, row: Option<i32>, end: usize }

fn ref_part(b: &[u8], i: usize) -> Option<RefPart> {
    let abs_c = b.get(i) == Some(&b'$');
    let cs = if abs_c { i + 1 } else { i };
    let mut j = cs;
    while j < b.len() && b[j].is_ascii_alphabetic() { j += 1; }
    if !(1..=3).contains(&(j - cs)) { return None; }
    let col = b[cs..j].iter().fold(0i32, |n, l| n * 26 + (l.to_ascii_uppercase() - b'A') as i32 + 1);
    if col > MAX_COLUMN { return None; }
    let abs_r = b.get(j) == Some(&b'$');
    let rs = if abs_r { j + 1 } else { j };
    let mut k = rs;
    while k < b.len() && b[k].is_ascii_digit() { k += 1; }
    if k == rs { return (!abs_r).then_some(RefPart { abs_c, col, abs_r, row: None, end: j }); }
    let row = std::str::from_utf8(&b[rs..k]).ok()?.parse::<i32>().ok().filter(|r| (1..=MAX_ROW).contains(r))?;
    Some(RefPart { abs_c, col, abs_r, row: Some(row), end: k })
}

fn push_part(out: &mut Vec<u8>, part: RefPart, col: i32, row: Option<i32>) {
    if part.abs_c { out.push(b'$'); }
    out.extend_from_slice(column_name(col).as_bytes());
    if let Some(row) = row {
        if part.abs_r { out.push(b'$'); }
        out.extend_from_slice(row.to_string().as_bytes());
    }
}

/// Rewrite the references in a validation formula that point at the edited
/// sheet after a structural row/column insertion or deletion. `targets` tells
/// from a reference's sheet qualifier (`None` when bare) whether it is on the
/// edited sheet. Unlike copy shifting, absolute markers do not pin a
/// reference here: `$B$2` really moves when rows are inserted before it.
/// A range moves as one, so deleting its first or last row shrinks
/// `$D$1:$D$3` rather than breaking an end; only a fully deleted range
/// becomes `#REF!`. Strings are left untouched.
pub(crate) fn adjust_formula_references(formula: &str, shift: Shift, targets: &dyn Fn(Option<&str>) -> bool) -> String {
    let body = formula.trim().strip_prefix('=').unwrap_or(formula.trim());
    let b = body.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'$';
    let ends_ref = |j: usize| b.get(j).is_none_or(|&n| !is_ident(n) && n != b'(' && n != b'!' && n != b'[');
    let mut out = Vec::with_capacity(body.len() + 8);
    // The sheet qualifier just read, with the index its reference starts at.
    let mut qualifier: Option<(String, usize)> = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            let mut name = Vec::new();
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == c {
                    if b.get(j + 1) != Some(&c) { break; }
                    j += 1;
                }
                name.push(b[j]);
                j += 1;
            }
            let end = (j + 1).min(b.len());
            out.extend_from_slice(&b[i..end]);
            if c == b'\'' && b.get(end) == Some(&b'!') { qualifier = Some((String::from_utf8_lossy(&name).into_owned(), end + 1)); }
            i = end;
            continue;
        }
        if c == b'[' {
            let end = crate::bracket_end(b, i);
            out.extend_from_slice(&b[i..end]);
            i = end;
            continue;
        }
        if c == b'!' {
            if qualifier.as_ref().is_none_or(|q| q.1 != i + 1) {
                let mut start = i;
                while start > 0 && !delimiter(b[start - 1]) { start -= 1; }
                // `[1]Sheet!A1` is another workbook: never the edited sheet.
                let name = if start > 0 && b[start - 1] == b']' { "[external]".to_string() } else { body[start..i].to_string() };
                qualifier = Some((name, i + 1));
            }
            out.push(c);
            i += 1;
            continue;
        }
        let starts = (c.is_ascii_alphabetic() || c == b'$') && (i == 0 || !(is_ident(b[i - 1]) || b[i - 1] == b']'));
        if let Some(first) = ref_part(b, i).filter(|_| starts) {
            let second = (b.get(first.end) == Some(&b':')).then(|| ref_part(b, first.end + 1)).flatten().filter(|p| p.row.is_some() == first.row.is_some());
            let end = second.map_or(first.end, |p| p.end);
            if (first.row.is_some() || second.is_some()) && ends_ref(end) {
                let sheet = qualifier.as_ref().filter(|q| q.1 == i).map(|q| q.0.as_str());
                if !targets(sheet) {
                    out.extend_from_slice(&b[i..end]);
                } else if let Some(second) = second {
                    let (c1, c2) = (first.col.min(second.col), first.col.max(second.col));
                    let moved = match (first.row, second.row) {
                        (Some(a), Some(z)) => shift.range((a.min(z), c1, a.max(z), c2)).map(|(r1, c1, r2, c2)| (Some(r1), c1, Some(r2), c2)),
                        _ if shift.rows => Some((None, c1, None, c2)),
                        _ => shift.span(c1, c2).map(|(c1, c2)| (None, c1, None, c2)),
                    };
                    match moved {
                        Some((r1, c1, r2, c2)) => {
                            push_part(&mut out, first, c1, r1);
                            out.push(b':');
                            push_part(&mut out, second, c2, r2);
                        }
                        None => out.extend_from_slice(b"#REF!"),
                    }
                } else {
                    match first.row.and_then(|row| shift.cell((row, first.col))) {
                        Some((row, col)) => push_part(&mut out, first, col, Some(row)),
                        None => out.extend_from_slice(b"#REF!"),
                    }
                }
                i = end;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| body.to_string())
}

fn adjust_rule_formulas(rule: &mut DataValidation, shift: Shift, targets: &dyn Fn(Option<&str>) -> bool) {
    for slot in [&mut rule.formula1, &mut rule.formula2] {
        let Some(formula) = slot.as_deref() else { continue };
        let adjusted = adjust_formula_references(formula, shift, targets);
        if adjusted != formula.trim().strip_prefix('=').unwrap_or(formula.trim()) { *slot = Some(adjusted); }
    }
}

/// Adjust the formulas of a rule whose range becomes `sqref`. They are
/// written for the rule's anchor, so they first move to the cell that
/// becomes the new anchor (its old one may be deleted, or a whole column
/// keeps its first row over an insertion) and then adjust like any formula.
fn adjust_anchored_formulas(rule: &mut DataValidation, sqref: &str, shift: Shift, targets: &dyn Fn(Option<&str>) -> bool) {
    let (Some(old), Some(new)) = (sqref_anchor(&rule.sqref), sqref_anchor(sqref)) else { return adjust_rule_formulas(rule, shift, targets) };
    if let Some(from) = shift.cell_origin(new) {
        shift_rule_formulas(rule, from.0 - old.0, from.1 - old.1);
        adjust_rule_formulas(rule, shift, targets);
    } else {
        adjust_rule_formulas(rule, shift, targets);
        if let Some(moved) = shift.cell(old) { shift_rule_formulas(rule, new.0 - moved.0, new.1 - moved.1); }
    }
}

/// Relative references in a rule's formulas are written for the top-left
/// cell of its first range: the anchor IronCalc uses for conditional
/// formatting (`cf_sqref_anchor`) and this rule set used before.
fn sqref_anchor(sqref: &str) -> Option<(i32, i32)> {
    sqref_ranges(sqref).first().map(|r| (r.0, r.1))
}

fn shift_rule_formulas(rule: &mut DataValidation, dr: i32, dc: i32) {
    if dr == 0 && dc == 0 { return; }
    for slot in [&mut rule.formula1, &mut rule.formula2] {
        if let Some(formula) = slot.as_deref().map(str::trim).filter(|formula| !formula.is_empty()) {
            let body = formula.strip_prefix('=').unwrap_or(formula);
            *slot = Some(crate::shift_formula(&format!("={body}"), dr, dc).trim_start_matches('=').to_string());
        }
    }
}

/// Give `rule` a clipped or moved range; relative formula references follow
/// its anchor, so the cells that keep the rule keep their effective formula.
fn set_sqref(rule: &mut DataValidation, sqref: String) {
    if let (Some(old), Some(new)) = (sqref_anchor(&rule.sqref), sqref_anchor(&sqref)) { shift_rule_formulas(rule, new.0 - old.0, new.1 - old.1); }
    rule.sqref = sqref;
}

/// Ranges moved by a paste, cut at the sheet edge.
fn shift_sqref(sqref: &str, dr: i32, dc: i32) -> String {
    sqref_ranges(sqref).into_iter().filter_map(|(r1, c1, r2, c2)| intersect_range((r1 + dr, c1 + dc, r2 + dr, c2 + dc), (1, 1, MAX_ROW, MAX_COLUMN))).map(range_reference).collect::<Vec<_>>().join(" ")
}

fn normalize_operands(rule: &mut DataValidation) {
    for slot in [&mut rule.formula1,&mut rule.formula2] {
        let Some(text)=slot.as_deref().map(str::trim).filter(|text|!text.is_empty()) else {continue};
        if text.starts_with('=')||text.parse::<f64>().is_ok() {continue}
        let serial=match rule.kind {
            DvKind::Date=>date_serial_input(text).map(f64::from),
            DvKind::Time=>time_serial_input(text),
            _=>None,
        };
        if let Some(serial)=serial {*slot=Some(serial.to_string());}
    }
}

fn without_overlaps(rules: Vec<DataValidation>, sqref: &str, skip: Option<usize>) -> Vec<DataValidation> {
    rules.into_iter().enumerate().filter_map(|(index, mut rule)| {
        if skip == Some(index) { return None; }
        let kept = subtract_sqref_many(&rule.sqref, sqref);
        set_sqref(&mut rule, kept);
        (!rule.sqref.is_empty()).then_some(rule)
    }).collect()
}

impl Workbook {
    pub fn dv_list(&self, sheet: u32) -> Vec<DataValidation> {
        self.sheet_name(sheet).and_then(|name| self.validations.get(&name).cloned()).unwrap_or_default()
    }

    pub fn dv_at(&self, sheet: u32, row: i32, column: i32) -> Option<DataValidation> {
        self.dv_list(sheet).into_iter().find(|rule| sqref_ranges(&rule.sqref).iter().any(|range| row >= range.0 && row <= range.2 && column >= range.1 && column <= range.3))
    }

    /// The first validation rule overlapping the current selection, if any.
    pub fn dv_for_selection(&self) -> Option<(usize, DataValidation)> {
        let sheet = self.model.get_selected_sheet();
        let selection = self.selection();
        self.dv_list(sheet).into_iter().enumerate().find(|(_, rule)| sqref_ranges(&rule.sqref).iter().any(|range| overlaps(*range, selection)))
    }

    fn check_dv_definition(&self, sheet: u32, rule: &DataValidation) -> Result<(), String> {
        if sqref_ranges(&rule.sqref).is_empty() { return Err("Invalid data validation range".into()); }
        if rule.kind == DvKind::Any { return Ok(()); }
        let f1 = rule.formula1.as_deref().map(str::trim).filter(|f| !f.is_empty()).ok_or("Data validation requires the first value")?;
        match rule.kind {
            DvKind::List if inline_list(f1).is_some() => {}
            DvKind::List | DvKind::Custom => self.strict_formula(f1, sheet)?,
            DvKind::Whole | DvKind::Decimal | DvKind::Date | DvKind::Time | DvKind::TextLength => self.strict_formula(f1, sheet)?,
            DvKind::Any => {}
        }
        if rule.operator.needs_two() && !matches!(rule.kind, DvKind::List | DvKind::Custom | DvKind::Any) {
            let f2 = rule.formula2.as_deref().map(str::trim).filter(|f| !f.is_empty()).ok_or("Data validation requires the second value")?;
            self.strict_formula(f2, sheet)?;
        }
        Ok(())
    }

    pub fn dv_add(&mut self, sheet: u32, mut rule: DataValidation) -> Result<(), String> {
        let name = self.sheet_name(sheet).ok_or("Invalid worksheet")?;
        if rule.sqref.trim().is_empty() { rule.sqref = selection_sqref(self.selection()); }
        normalize_operands(&mut rule);
        self.check_dv_definition(sheet, &rule)?;
        let mut rules = without_overlaps(self.validations.get(&name).cloned().unwrap_or_default(), &rule.sqref, None);
        rules.push(rule);
        self.validations.insert(name.clone(), rules);
        self.validation_dirty.insert(name);
        Ok(())
    }

    pub fn dv_update(&mut self, sheet: u32, index: usize, mut rule: DataValidation) -> Result<(), String> {
        let name = self.sheet_name(sheet).ok_or("Invalid worksheet")?;
        if rule.sqref.trim().is_empty() { rule.sqref = selection_sqref(self.selection()); }
        normalize_operands(&mut rule);
        self.check_dv_definition(sheet, &rule)?;
        let existing = self.validations.get(&name).cloned().unwrap_or_default();
        if index >= existing.len() { return Err("Data validation rule not found".into()); }
        let mut rules = without_overlaps(existing, &rule.sqref, Some(index));
        if index >= rules.len() { rules.push(rule); } else { rules.insert(index, rule); }
        self.validations.insert(name.clone(), rules);
        self.validation_dirty.insert(name);
        Ok(())
    }

    pub fn dv_delete(&mut self, sheet: u32, index: usize) -> Result<(), String> {
        let name = self.sheet_name(sheet).ok_or("Invalid worksheet")?;
        let mut rules = self.validations.get(&name).cloned().unwrap_or_default();
        if index >= rules.len() { return Err("Data validation rule not found".into()); }
        rules.remove(index);
        self.validations.insert(name.clone(), rules);
        self.validation_dirty.insert(name);
        Ok(())
    }

    /// Clear validation in exactly the selected rectangle, splitting rules
    /// whose ranges extend outside it; returns how many rules were affected.
    pub fn dv_clear_selection(&mut self) -> usize {
        let sheet = self.model.get_selected_sheet();
        let Some(name) = self.sheet_name(sheet) else { return 0 };
        let selection = self.selection();
        let Some(rules) = self.validations.get(&name).cloned() else { return 0 };
        let mut affected = 0;
        let kept: Vec<_> = rules.into_iter().filter_map(|mut rule| {
            let sqref = subtract_sqref(&rule.sqref, selection);
            if sqref == rule.sqref { return Some(rule); }
            affected += 1;
            set_sqref(&mut rule, sqref);
            (!rule.sqref.is_empty()).then_some(rule)
        }).collect();
        if affected > 0 {
            self.validations.insert(name.clone(), kept);
            self.validation_dirty.insert(name);
        }
        affected
    }

    /// Adjust validation after a row/column insertion or deletion on
    /// `sheet`: its rules move, widen or shrink with their cells (a rule
    /// whose ranges were all deleted goes), and references to it move in the
    /// formulas of rules on every sheet. Unparseable foreign tokens are kept.
    pub fn dv_adjust_ranges(&mut self, sheet: u32, rows: bool, at: i32, count: i32, insert: bool) {
        let Some(edited) = self.sheet_name(sheet) else { return };
        let shift = Shift { rows, at, count, insert };
        let mut dirty = vec![];
        for (name, rules) in &mut self.validations {
            let own = *name == edited;
            let targets = |qualifier: Option<&str>| qualifier.map_or(own, |q| q.eq_ignore_ascii_case(&edited));
            let before = rules.clone();
            rules.retain_mut(|rule| {
                if own {
                    let sqref = adjust_sqref(&rule.sqref, shift);
                    adjust_anchored_formulas(rule, &sqref, shift, &targets);
                    rule.sqref = sqref;
                } else {
                    adjust_rule_formulas(rule, shift, &targets);
                }
                !rule.sqref.is_empty()
            });
            if *rules != before { dirty.push(name.clone()); }
        }
        self.validation_dirty.extend(dirty);
    }

    /// Validation rules intersecting a copied range, clipped to exactly the
    /// copied cells. Coordinates remain source-sheet coordinates; paste shifts
    /// them by the copy→paste delta.
    pub(crate) fn dv_clip(&self, sheet: u32, copy_range: (i32, i32, i32, i32)) -> Vec<DataValidation> {
        self.dv_list(sheet).into_iter().filter_map(|mut rule| {
            let sqref = sqref_ranges(&rule.sqref).into_iter().filter_map(|range| intersect_range(range, copy_range)).map(range_reference).collect::<Vec<_>>().join(" ");
            if sqref.is_empty() { None } else { set_sqref(&mut rule, sqref); Some(rule) }
        }).collect()
    }

    /// Remove validation from `cut` on `sheet`; the sheet's name if it has rules.
    fn dv_subtract(&mut self, sheet: u32, cut: (i32, i32, i32, i32)) -> Option<String> {
        let name = self.sheet_name(sheet)?;
        let rules = self.validations.get_mut(&name)?;
        rules.retain_mut(|rule| {
            let sqref = subtract_sqref(&rule.sqref, cut);
            if sqref != rule.sqref { set_sqref(rule, sqref); }
            !rule.sqref.is_empty()
        });
        Some(name)
    }

    /// Apply copied validation to a paste target. `source_range` is the
    /// rectangle the rules were clipped to; a normal paste first clears
    /// validation in the same-sized target (copying cells with no validation
    /// clears it too), then inserts shifted clipped copies. `cut` also
    /// removes validation from the source rectangle, completing the move.
    pub(crate) fn dv_paste(&mut self, target_sheet: u32, source_sheet: u32, source_range: (i32, i32, i32, i32), anchor: (i32, i32), copied: &[DataValidation], cut: bool) {
        let (dr, dc) = (anchor.0 - source_range.0, anchor.1 - source_range.1);
        let target = (anchor.0, anchor.1, (source_range.2 + dr).min(MAX_ROW), (source_range.3 + dc).min(MAX_COLUMN));
        let mut dirty = vec![];
        dirty.extend(self.dv_subtract(target_sheet, target));
        if cut { dirty.extend(self.dv_subtract(source_sheet, source_range)); }
        if !copied.is_empty() && let Some(name) = self.sheet_name(target_sheet) {
            let rules = self.validations.entry(name.clone()).or_default();
            for copied_rule in copied {
                let mut rule = copied_rule.clone();
                let sqref = shift_sqref(&rule.sqref, dr, dc);
                if sqref.is_empty() { continue; }
                // Formulas shift like cell formulas, plus any edge clipping.
                set_sqref(&mut rule, sqref);
                rules.push(rule);
            }
            dirty.push(name);
        }
        self.validation_dirty.extend(dirty);
    }

    /// Validate one normalized typed input without mutating the workbook.
    /// Paste/fill paths intentionally do not call this: like Excel, the check
    /// is for interactive typed entry, not every bulk mutation.
    pub fn validate_input(&self, sheet: u32, row: i32, column: i32, text: &str) -> Result<(), String> {
        let Some(rule) = self.dv_at(sheet, row, column) else { return Ok(()); };
        if text.is_empty() {
            return if rule.allow_blank { Ok(()) } else { Err(validation_message(&rule)) };
        }
        if rule.kind == DvKind::Any { return Ok(()); }
        let input=if rule.kind==DvKind::Time {time_serial_input(text).map(|serial|serial.to_string()).unwrap_or_else(||text.to_string())} else {text.to_string()};
        let mut sim = UserModel::from_bytes(&self.model.to_bytes(), LANG)?;
        sim.set_user_input(sheet, row, column, &input)?;
        sim.evaluate();
        let value = sim.get_model().get_cell_value_by_index(sheet, row, column)?;
        let anchor = sqref_anchor(&rule.sqref).unwrap_or((row, column));
        let pass = match rule.kind {
            DvKind::Any => true,
            DvKind::Whole | DvKind::Decimal | DvKind::Date | DvKind::Time | DvKind::TextLength => {
                let first = eval_at(&mut sim, sheet, anchor, (row, column), rule.formula1.as_deref()).as_ref().and_then(number);
                let second = if rule.operator.needs_two() { eval_at(&mut sim, sheet, anchor, (row, column), rule.formula2.as_deref()).as_ref().and_then(number) } else { None };
                let subject = if rule.kind == DvKind::TextLength {
                    // LEN of the cell itself: a number counts as its text, so `=1+1` has length 1.
                    let own = format!("LEN({}{})", column_name(column), row);
                    eval_at(&mut sim, sheet, (row, column), (row, column), Some(&own)).as_ref().and_then(number).unwrap_or(f64::NAN)
                } else {
                    number(&value).unwrap_or(f64::NAN)
                };
                if !subject.is_finite() { false } else {
                    let type_ok = match rule.kind {
                        DvKind::Whole => subject.fract() == 0.,
                        DvKind::Time => (0. ..1.).contains(&subject),
                        _ => true,
                    };
                    type_ok && first.is_some_and(|first| compare(rule.operator, subject, first, second))
                }
            }
            DvKind::List => {
                let formula = rule.formula1.as_deref().unwrap_or_default();
                if let Some(items) = inline_list(formula) {
                    items.iter().any(|item| item.eq_ignore_ascii_case(&display_string(&value)))
                } else if let Some((list_sheet, (r1, c1, r2, c2))) = list_reference(formula, sheet, self) {
                    let mut found = false;
                    if let Ok(ws) = sim.get_model().workbook.worksheet(list_sheet) {
                        for (r, c, _) in ws.sheet_data.cells() {
                            if r >= r1 && r <= r2 && c >= c1 && c <= c2 && let Ok(candidate) = sim.get_model().get_cell_value_by_index(list_sheet, r, c) && same_value(&candidate, &value) {
                                found = true;
                                break;
                            }
                        }
                    }
                    found
                } else { false }
            }
            DvKind::Custom => match eval_at(&mut sim, sheet, anchor, (row, column), rule.formula1.as_deref()) {
                Some(CellValue::Boolean(b)) => b,
                Some(CellValue::Number(n)) => n != 0.,
                _ => false,
            },
        };
        if pass { Ok(()) } else { Err(validation_message(&rule)) }
    }

    /// The input that enters a dropdown choice: the item as typed when that
    /// passes the rule, else the item as literal text, so a choice such as
    /// `001` is not re-typed into the number 1 and then rejected.
    pub fn dv_choice_input(&self, sheet: u32, row: i32, column: i32, choice: &str) -> String {
        let literal = format!("'{choice}");
        if self.validate_input(sheet, row, column, choice).is_err() && self.validate_input(sheet, row, column, &literal).is_ok() { literal } else { choice.to_string() }
    }

    /// Values offered by a list validation at this cell, for the in-cell dropdown.
    pub fn dv_list_values(&self, sheet: u32, row: i32, column: i32) -> Vec<String> {
        let Some(rule) = self.dv_at(sheet, row, column) else { return vec![] };
        if rule.kind != DvKind::List || !rule.in_cell_dropdown { return vec![]; }
        let formula = rule.formula1.as_deref().unwrap_or_default();
        if let Some(items) = inline_list(formula) { return items; }
        let Some((list_sheet, (r1, c1, r2, c2))) = list_reference(formula, sheet, self) else { return vec![]; };
        let mut out: Vec<String> = vec![];
        let mut seen: HashSet<String> = HashSet::new();
        if let Ok(ws) = self.model.get_model().workbook.worksheet(list_sheet) {
            for (r, c, _) in ws.sheet_data.cells() {
                if r >= r1 && r <= r2 && c >= c1 && c <= c2 && let Ok(value) = self.model.get_model().get_cell_value_by_index(list_sheet, r, c) {
                    let text = display_string(&value);
                    if !text.is_empty() && seen.insert(text.to_ascii_lowercase()) { out.push(text); }
                    if out.len() >= 100 { break; }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    fn rule(kind: DvKind, formula1: &str) -> DataValidation {
        DataValidation { sqref: "A1:A4".into(), kind, formula1: Some(formula1.into()), ..Default::default() }
    }

    #[test]
    fn parse_write_and_xlsx_roundtrip_preserve_validation_metadata() {
        let xml = r#"<worksheet><dataValidations count="1"><dataValidation type="whole" operator="between" allowBlank="1" showDropDown="1" showInputMessage="1" promptTitle="in" prompt="hello" showErrorMessage="1" errorStyle="warning" errorTitle="bad" error="no" sqref="A1 A3:A4"><formula1>1</formula1><formula2>10</formula2></dataValidation></dataValidations></worksheet>"#;
        let rules = parse(xml);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].kind, DvKind::Whole);
        assert!(!rules[0].in_cell_dropdown);
        assert_eq!(rules[0].formula2.as_deref(), Some("10"));
        let written = to_xml(&rules).unwrap();
        assert!(written.contains("type=\"whole\""));
        assert!(written.contains("errorStyle=\"warning\""));
        assert!(written.contains("sqref=\"A1 A3:A4\""));

        let mut w = Workbook::new("dv");
        let mut dv = rule(DvKind::Whole, "1");
        dv.formula2 = Some("10".into());
        dv.prompt_title = "输入".into();
        dv.prompt = "一到十".into();
        dv.error = "只能输入一到十".into();
        w.dv_add(0, dv.clone()).unwrap();
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "dv").unwrap();
        let out = back.dv_list(0);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, DvKind::Whole);
        assert_eq!(out[0].formula1.as_deref(), Some("1"));
        assert_eq!(out[0].formula2.as_deref(), Some("10"));
        assert_eq!(out[0].prompt, "一到十");
        assert_eq!(out[0].error, "只能输入一到十");
    }

    #[test]
    fn foreign_xlsx_validation_is_editable_enforced_and_preserved_until_edited() {
        let w=Workbook::new("foreign dv");
        let mut pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let part=crate::preserve::sheet_parts(&pkg,&main)[0].1.clone();
        let xml=pkg.text(&part).unwrap().replace("</worksheet>",r#"<dataValidations count="1"><dataValidation type="list" allowBlank="1" showErrorMessage="1" errorTitle="Pick" error="Choose red or blue" sqref="B1:B4"><formula1>"red,blue"</formula1></dataValidation></dataValidations></worksheet>"#);
        pkg.put(&part,xml,None);
        let mut w=Workbook::open(&pkg.write(),FileKind::Xlsx,"foreign dv").unwrap();
        assert_eq!(w.dv_list(0).len(),1);
        assert!(w.validate_input(0,1,2,"red").is_ok());
        assert!(w.validate_input(0,1,2,"green").is_err_and(|e|e.contains("Pick: Choose red or blue")));
        let untouched_pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let untouched=untouched_pkg.text(&part).unwrap();
        assert!(untouched.contains("errorTitle=\"Pick\""));
        let mut edit=w.dv_list(0).remove(0);edit.error="choose carefully".into();
        w.dv_update(0,0,edit).unwrap();
        let edited_pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let edited=edited_pkg.text(&part).unwrap();
        assert!(edited.contains("error=\"choose carefully\""));
        let back=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"foreign dv back").unwrap();
        assert_eq!(back.dv_list(0)[0].error,"choose carefully");
    }

    #[test]
    fn typed_input_validation_numeric_list_range_custom_and_blank() {
        let mut w = Workbook::new("dv input");
        let mut whole = rule(DvKind::Whole, "1");
        whole.formula2 = Some("10".into());
        w.dv_add(0, whole).unwrap();
        for bad in ["0", "11", "1.5", "x"] { assert!(w.validate_input(0, 1, 1, bad).is_err(), "{bad}"); }
        for good in ["1", "10", "=5+1"] { assert!(w.validate_input(0, 1, 1, good).is_ok(), "{good}"); }

        let mut list = rule(DvKind::List, "\"red,blue\"");
        list.sqref = "B1:B4".into();
        w.dv_add(0, list).unwrap();
        assert!(w.validate_input(0, 1, 2, "red").is_ok());
        assert!(w.validate_input(0, 1, 2, "BLUE").is_ok());
        assert!(w.validate_input(0, 1, 2, "green").is_err());
        assert_eq!(w.dv_list_values(0, 1, 2), vec!["red", "blue"]);

        w.model.set_user_input(0, 1, 4, "east").unwrap();
        w.model.set_user_input(0, 2, 4, "west").unwrap();
        let mut ranged = rule(DvKind::List, "$D$1:$D$2");
        ranged.sqref = "C1:C4".into();
        w.dv_add(0, ranged).unwrap();
        assert!(w.validate_input(0, 1, 3, "west").is_ok());
        assert!(w.validate_input(0, 1, 3, "north").is_err());
        assert_eq!(w.dv_list_values(0, 1, 3), vec!["east", "west"]);

        w.model.new_sheet().unwrap();
        w.rename_sheet(1,"数据 表").unwrap();
        w.model.set_user_input(1,1,1,"甲").unwrap();
        w.model.set_user_input(1,2,1,"乙").unwrap();
        let mut foreign=rule(DvKind::List,"'数据 表'!$A$1:$A$2");foreign.sqref="G1".into();
        w.dv_add(0,foreign).unwrap();
        assert!(w.validate_input(0,1,7,"乙").is_ok());
        assert_eq!(w.dv_list_values(0,1,7),vec!["甲","乙"]);

        w.set_defined_name(None,"Choices",None,"=Sheet1!$D$1:$D$2").unwrap();
        let mut named=rule(DvKind::List,"Choices");
        named.sqref="F1".into();
        w.dv_add(0,named).unwrap();
        assert!(w.validate_input(0,1,6,"east").is_ok());
        assert_eq!(w.dv_list_values(0,1,6),vec!["east","west"]);

        let mut custom = rule(DvKind::Custom, "MOD(A1,2)=1");
        custom.sqref = "A5:A8".into();
        custom.formula1 = Some("MOD(A5,2)=1".into());
        w.dv_add(0, custom).unwrap();
        assert!(w.validate_input(0, 5, 1, "3").is_ok());
        assert!(w.validate_input(0, 5, 1, "4").is_err());

        let mut strict_blank = rule(DvKind::Whole, "1");
        strict_blank.sqref = "E1".into();
        strict_blank.allow_blank = false;
        strict_blank.formula2 = Some("2".into());
        w.dv_add(0, strict_blank).unwrap();
        assert!(w.validate_input(0, 1, 5, "").is_err());
    }

    #[test]
    fn adding_or_updating_overlapping_validation_replaces_only_the_overlap() {
        let mut w=Workbook::new("dv overlap");
        let mut original=rule(DvKind::Whole,"1");original.operator=DvOperator::Equal;
        w.dv_add(0,original).unwrap();
        let mut overlapping=rule(DvKind::List,"\"x,y\"");overlapping.sqref="A2:B2".into();
        w.dv_add(0,overlapping).unwrap();
        let rules=w.dv_list(0);
        assert_eq!(rules.len(),2);
        assert_eq!(rules[0].sqref,"A1 A3:A4");
        assert_eq!(rules[1].sqref,"A2:B2");
        assert!(w.dv_at(0,1,1).is_some());
        assert_eq!(w.dv_at(0,2,1).unwrap().kind,DvKind::List);
        assert_eq!(w.dv_at(0,3,1).unwrap().kind,DvKind::Whole);

        let mut edited=w.dv_list(0)[1].clone();edited.sqref="A1".into();
        w.dv_update(0,1,edited).unwrap();
        let kinds=(0..4).map(|row|w.dv_at(0,row+1,1).map(|r|r.kind)).collect::<Vec<_>>();
        assert_eq!(kinds,vec![Some(DvKind::List),None,Some(DvKind::Whole),Some(DvKind::Whole)]);
    }

    #[test]
    fn validation_edits_survive_undo_redo_and_sheet_rename() {
        let mut w=Workbook::new("dv history");
        let mut history=crate::history::WorkbookHistory::new(&w);
        let mut dv=rule(DvKind::Whole,"1");dv.formula2=Some("5".into());
        w.dv_add(0,dv).unwrap();assert!(history.record(&w));
        assert_eq!(w.dv_list(0).len(),1);
        history.undo(&mut w).unwrap();assert!(w.dv_list(0).is_empty());
        history.redo(&mut w).unwrap();assert_eq!(w.dv_list(0).len(),1);
        w.rename_sheet(0,"Data").unwrap();
        assert!(!w.dv_list(0).is_empty());
        let bytes=w.save(FileKind::Xlsx).unwrap();
        let back=Workbook::open(&bytes,FileKind::Xlsx,"renamed").unwrap();
        assert_eq!(back.validations.keys().cloned().collect::<Vec<_>>(),vec!["Data".to_string()]);
        assert_eq!(back.dv_list(0).len(),1);
    }

    #[test]
    fn sheet_rename_updates_direct_cross_sheet_validation_sources() {
        assert_eq!(renamed_sheet_references("'数据 表'!$A$1:$A$2","数据 表","New Data").as_deref(),Some("'New Data'!$A$1:$A$2"));
        assert_eq!(renamed_sheet_references("=Data!A1","Data","O'Brien").as_deref(),Some("='O''Brien'!A1"));
        assert_eq!(renamed_sheet_references("=SUM(Data!A1,\"Data!A1\")+Data!B2","Data","New").as_deref(),Some("=SUM('New'!A1,\"Data!A1\")+'New'!B2"));

        let mut w=Workbook::new("dv rename source");
        w.model.new_sheet().unwrap();
        w.rename_sheet(1,"Entry").unwrap();
        let mut list=rule(DvKind::List,"Sheet1!$A$1:$A$2");list.sqref="A1".into();
        w.dv_add(1,list).unwrap();
        w.rename_sheet(0,"Data Source").unwrap();
        assert_eq!(w.dv_list(1)[0].formula1.as_deref(),Some("'Data Source'!$A$1:$A$2"));
        assert!(w.validation_dirty.contains("Entry"));
    }

    #[test]
    fn validation_ranges_follow_inserted_and_deleted_rows_columns() {
        let mut w=Workbook::new("dv ranges");
        let mut dv=rule(DvKind::Whole,"B3");dv.sqref="A2:A5 C1:D2".into();dv.formula2=Some("$C$4".into());
        w.dv_add(0,dv).unwrap();
        w.dv_adjust_ranges(0,true,3,2,true);
        assert_eq!(w.dv_list(0)[0].sqref,"A2:A7 C1:D2");
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("B5"));
        assert_eq!(w.dv_list(0)[0].formula2.as_deref(),Some("$C$6"));
        w.dv_adjust_ranges(0,false,2,1,true);
        assert_eq!(w.dv_list(0)[0].sqref,"A2:A7 D1:E2");
        w.dv_adjust_ranges(0,true,3,2,false);
        assert_eq!(w.dv_list(0)[0].sqref,"A2:A5 D1:E2");
        w.dv_adjust_ranges(0,false,1,3,false);
        assert_eq!(w.dv_list(0)[0].sqref,"A1:B2");
        // The A2 anchor (first range) went; old D1 becomes the anchor. B3 was A2 + (1,2), so
        // D1 + (1,2) = F2, which lands on C2 once A:C are gone.
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("C2"));
        assert_eq!(w.dv_list(0)[0].formula2.as_deref(),Some("$A$4"));
        w.dv_adjust_ranges(0,true,1,5,false);
        w.dv_adjust_ranges(0,true,1,2,false);
        assert!(w.dv_list(0).is_empty());
    }

    #[test]
    fn x14_extension_validation_is_read_and_rewritten_once_as_standard_xml() {
        let w=Workbook::new("x14 dv");
        let mut pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let part=crate::preserve::sheet_parts(&pkg,&main)[0].1.clone();
        let x14=r#"<extLst><ext uri="{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:dataValidations count="1"><x14:dataValidation type="list" allowBlank="1" showErrorMessage="1"><x14:formula1><xm:f>"yes,no"</xm:f></x14:formula1><xm:sqref>C1</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst>"#;
        let xml=pkg.text(&part).unwrap().replace("</worksheet>",&format!("{x14}</worksheet>"));
        pkg.put(&part,xml,None);
        let mut w=Workbook::open(&pkg.write(),FileKind::Xlsx,"x14 dv").unwrap();
        assert_eq!(w.dv_list(0).len(),1,"x14 rule should be editable");
        assert!(w.validate_input(0,1,3,"yes").is_ok());
        let mut edit=w.dv_list(0).remove(0);edit.error="pick yes or no".into();
        w.dv_update(0,0,edit).unwrap();
        let out=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let xml=out.text(&part).unwrap();
        assert_eq!(xml.matches("<dataValidation ").count(),1,"one standard rule: {xml}");
        assert!(!xml.contains("x14:dataValidations"),"extension duplicate survived: {xml}");
        assert!(xml.contains("<dataValidation"),"standard rule missing: {xml}");
    }

    #[test]
    fn copy_and_cut_paste_move_clipped_validation_and_blank_copies_clear_it() {
        let mut w=Workbook::new("dv copy");
        let mut list=rule(DvKind::List,"\"red,blue\"");list.sqref="A1:C3".into();
        w.dv_add(0,list).unwrap();
        let mut history=crate::history::WorkbookHistory::new(&w);
        w.select((2,2),(3,2));
        let clip=w.copy().unwrap();
        w.select((5,5),(5,5));
        w.paste(Some(&clip),&clip.csv,false).unwrap();
        assert!(history.record(&w));
        assert!(w.dv_at(0,5,5).is_some());
        assert!(w.dv_at(0,6,5).is_some());
        assert!(w.dv_at(0,5,6).is_none(),"copy clipped the rule to the copied cells");
        assert!(w.dv_at(0,2,2).is_some(),"copy left the source rule intact");
        assert_eq!(w.dv_at(0,5,5).unwrap().formula1.as_deref(),Some("\"red,blue\""),"quoted inline lists are not shifted as references");
        assert!(history.undo(&mut w).unwrap());
        assert!(w.dv_at(0,5,5).is_none(),"undo removes pasted validation");
        assert!(history.redo(&mut w).unwrap());
        assert!(w.dv_at(0,5,5).is_some(),"redo restores pasted validation");

        let mut custom=rule(DvKind::Custom,"ISODD(B2)");custom.sqref="B2:B3".into();
        w.dv_update(0,0,custom).unwrap();
        w.select((2,2),(3,2));
        let clip=w.copy().unwrap();
        w.select((12,4),(12,4));
        w.paste(Some(&clip),&clip.csv,false).unwrap();
        assert_eq!(w.dv_at(0,12,4).unwrap().formula1.as_deref(),Some("ISODD(D12)"),"copied validation formulas shift like cell formulas");
        w.select((5,5),(6,5));
        let moving=w.copy().unwrap();
        w.select((8,5),(8,5));
        w.paste(Some(&moving),&moving.csv,true).unwrap();
        assert!(w.dv_at(0,8,5).is_some());
        assert!(w.dv_at(0,9,5).is_some());
        assert!(w.dv_at(0,5,5).is_none());
        assert!(w.dv_at(0,6,5).is_none());

        w.model.set_user_input(0,20,26,"x").unwrap();
        w.select((10,1),(10,1));
        let blank=w.copy().unwrap();
        w.select((8,5),(8,5));
        w.paste(Some(&blank),&blank.csv,false).unwrap();
        assert!(w.dv_at(0,8,5).is_none(),"blank copied cells clear target validation");
        assert!(w.dv_at(0,9,5).is_some(),"outside the pasted rectangle survives");
    }

    #[test]
    fn date_and_time_inputs_use_serial_values() {
        let mut w=Workbook::new("dv date time");
        let mut date=rule(DvKind::Date,"2024-01-01");date.formula2=Some("2024-12-31".into());
        w.dv_add(0,date).unwrap();
        let mut time=rule(DvKind::Time,"9:00");time.sqref="B1".into();time.formula2=Some("17:00".into());
        w.dv_add(0,time).unwrap();
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("45292"));
        assert!(w.validate_input(0,1,1,"2024-06-01").is_ok());
        assert!(w.validate_input(0,1,1,"2025-06-01").is_err());
        assert!(w.validate_input(0,1,2,"12:00").is_ok());
        assert!(w.validate_input(0,1,2,"18:00").is_err());
    }

    #[test]
    fn invalid_definitions_and_clear_are_atomic_and_tracked() {
        let mut w = Workbook::new("dv atomic");
        let before = w.model.to_bytes();
        for bad in ["", "A1)", "SUM(1,2))"] {
            let mut dv = rule(DvKind::Whole, bad);
            dv.formula2 = Some("10".into());
            assert!(w.dv_add(0, dv).is_err(), "{bad}");
        }
        assert_eq!(w.model.to_bytes(), before);
        assert!(w.dv_list(0).is_empty());
        let mut good = rule(DvKind::Decimal, "0");
        good.formula2 = Some("1".into());
        w.dv_add(0, good).unwrap();
        w.select((10, 10), (10, 10));
        assert_eq!(w.dv_clear_selection(), 0);
        w.select((2, 1), (3, 1));
        assert_eq!(w.dv_clear_selection(), 1);
        assert_eq!(w.dv_list(0)[0].sqref,"A1 A4");
        assert!(w.dv_at(0,1,1).is_some());
        assert!(w.dv_at(0,2,1).is_none());
        assert!(w.dv_at(0,4,1).is_some());
        w.select((1, 1), (4, 1));
        assert_eq!(w.dv_clear_selection(), 1);
        assert!(w.dv_list(0).is_empty());
    }

    fn sheet_xml(w:&Workbook,index:usize)->String {
        let pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let part=crate::preserve::sheet_parts(&pkg,&main)[index].1.clone();
        pkg.text(&part).unwrap().to_string()
    }

    #[test]
    fn copying_whole_validated_columns_keeps_the_clip_sparse() {
        let mut w=Workbook::new("dv whole columns");
        w.model.set_user_input(0,1,1,"x").unwrap();
        let mut list=rule(DvKind::List,"\"a,b\"");list.sqref="A:J".into();
        w.dv_add(0,list).unwrap();
        w.select((1,1),(1_048_576,10));
        let clip=w.copy().unwrap();
        assert_eq!((clip.text.len(),clip.text[0].len(),clip.vals.len(),clip.styles.len()),(1,1,1,1),"blank validated cells are not materialized");
        assert_eq!(clip.validations.len(),1);
        assert_eq!(clip.validations[0].sqref,"A1:J1048576");
        w.select((1,12),(1,12));
        w.paste(Some(&clip),&clip.csv,false).unwrap();
        assert!(w.dv_at(0,1_048_576,21).is_some());
        assert!(w.dv_at(0,1_048_576,22).is_none());
        // Pasted lower down, the part that would fall off the sheet is cut.
        w.select((5,24),(5,24));
        w.paste(Some(&clip),&clip.csv,false).unwrap();
        let pasted=w.dv_list(0).into_iter().find(|rule|rule.sqref.starts_with('X')).unwrap();
        assert_eq!(pasted.sqref,"X5:AG1048576");
        assert!(!sheet_xml(&w,0).contains("1048577"));
    }

    #[test]
    fn paste_replaces_validation_across_the_copied_rectangle_and_cut_clears_it() {
        let mut w=Workbook::new("dv paste rectangle");
        let mut colors=rule(DvKind::List,"\"red,blue\"");colors.sqref="A1:A3".into();
        w.dv_add(0,colors).unwrap();
        let mut sides=rule(DvKind::List,"\"east,west\"");sides.sqref="D2:D3".into();
        w.dv_add(0,sides).unwrap();
        w.select((1,1),(3,1));
        let clip=w.copy().unwrap();
        w.select((1,4),(1,4));
        w.paste(Some(&clip),&clip.csv,false).unwrap();
        for row in 1..=3 {
            assert!(w.validate_input(0,row,4,"red").is_ok(),"D{row}");
            assert!(w.validate_input(0,row,4,"east").is_err(),"old rule still overlaps D{row}");
        }
        w.select((1,1),(3,1));
        let moving=w.copy().unwrap();
        w.select((1,6),(1,6));
        w.paste(Some(&moving),&moving.csv,true).unwrap();
        for row in 1..=3 {
            assert!(w.dv_at(0,row,1).is_none(),"cut left A{row} validated");
            assert!(w.dv_at(0,row,6).is_some());
        }
    }

    #[test]
    fn whole_axis_validation_survives_insertions_and_never_leaves_the_sheet() {
        let mut w=Workbook::new("dv bounds");
        w.model.new_sheet().unwrap();
        let mut column=rule(DvKind::Custom,"ISODD(A1)");column.sqref="A:A".into();
        w.dv_add(0,column).unwrap();
        let mut tail=rule(DvKind::Whole,"1");tail.sqref="C1048570:C1048576".into();tail.formula2=Some("9".into());
        w.dv_add(0,tail).unwrap();
        let mut row=rule(DvKind::Whole,"1");row.sqref="3:3".into();row.formula2=Some("9".into());
        w.dv_add(1,row).unwrap();
        for at in [1,5] {
            w.model.insert_rows(0,at,3).unwrap();
            w.dv_adjust_ranges(0,true,at,3,true);
        }
        w.model.insert_columns(0,1,2).unwrap();
        w.dv_adjust_ranges(0,false,1,2,true);
        w.model.insert_columns(1,1,2).unwrap();
        w.dv_adjust_ranges(1,false,1,2,true);
        let rules=w.dv_list(0);
        assert_eq!(rules[0].sqref,"C1:C1048576","a validated column stays the whole column");
        assert_eq!(rules[0].formula1.as_deref(),Some("ISODD(C1)"),"the first row still checks itself");
        assert_eq!(rules[1].sqref,"E1048576","the tail pushed past the last row is cut");
        assert_eq!(w.dv_list(1)[0].sqref,"A3:XFD3","a validated row stays the whole row");
        assert!(w.validate_input(0,1,3,"3").is_ok());
        assert!(w.validate_input(0,2,3,"4").is_err());
        w.model.delete_rows(0,1,2).unwrap();
        w.dv_adjust_ranges(0,true,1,2,false);
        assert_eq!(w.dv_list(0)[0].sqref,"C1:C1048576");
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("ISODD(C1)"));
        for index in [0,1] {
            let xml=sheet_xml(&w,index);
            assert!(!xml.contains("1048577")&&!xml.contains("XFE")&&!xml.contains("XFF"),"{xml}");
        }
        let back=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"dv bounds back").unwrap();
        assert_eq!(back.dv_list(0).iter().map(|r|r.sqref.as_str()).collect::<Vec<_>>(),vec!["C1:C1048576","E1048574"]);
        assert_eq!(back.dv_list(1)[0].sqref,"A3:XFD3");
    }

    #[test]
    fn structural_edits_move_only_references_to_the_edited_sheet() {
        let mut w=Workbook::new("dv cross sheet");
        w.rename_sheet(0,"Entry").unwrap();
        w.model.new_sheet().unwrap();
        w.rename_sheet(1,"Source Data").unwrap();
        w.model.set_user_input(1,2,2,"甲").unwrap();
        w.model.set_user_input(1,3,2,"乙").unwrap();
        let mut list=rule(DvKind::List,"'Source Data'!$B$2:$B$3");list.sqref="A1".into();
        w.dv_add(0,list).unwrap();
        let mut local=rule(DvKind::Custom,"AND($C$5>0,Entry!$C$5>0,'Source Data'!$C$5>0)");local.sqref="B1".into();
        w.dv_add(0,local).unwrap();
        let mut source=rule(DvKind::Custom,"Entry!$D$4>0");source.sqref="D1".into();
        w.dv_add(1,source).unwrap();
        w.validation_dirty.clear();
        w.model.insert_rows(1,2,1).unwrap();
        w.dv_adjust_ranges(1,true,2,1,true);
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("'Source Data'!$B$3:$B$4"),"the source follows its sheet");
        assert_eq!(w.dv_list(0)[1].formula1.as_deref(),Some("AND($C$5>0,Entry!$C$5>0,'Source Data'!$C$6>0)"));
        assert_eq!(w.dv_list(1)[0].formula1.as_deref(),Some("Entry!$D$4>0"));
        assert!(w.validation_dirty.contains("Entry"));
        assert_eq!(w.dv_list_values(0,1,1),vec!["甲","乙"]);
        w.model.insert_rows(0,1,1).unwrap();
        w.dv_adjust_ranges(0,true,1,1,true);
        assert_eq!(w.dv_list(0)[0].sqref,"A2");
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("'Source Data'!$B$3:$B$4"),"editing the validated sheet leaves the source alone");
        assert_eq!(w.dv_list(0)[1].formula1.as_deref(),Some("AND($C$6>0,Entry!$C$6>0,'Source Data'!$C$6>0)"));
        assert_eq!(w.dv_list(1)[0].formula1.as_deref(),Some("Entry!$D$5>0"),"other sheets' references to the edited sheet move");
        assert!(w.validate_input(0,2,1,"乙").is_ok());
    }

    #[test]
    fn deleting_list_source_end_rows_shrinks_the_range() {
        let mut w=Workbook::new("dv list shrink");
        for (row,value) in [(1,"east"),(2,"west"),(3,"north")] {w.model.set_user_input(0,row,4,value).unwrap();}
        let mut list=rule(DvKind::List,"$D$1:$D$3");list.sqref="A5".into();
        w.dv_add(0,list).unwrap();
        w.model.delete_rows(0,1,1).unwrap();
        w.dv_adjust_ranges(0,true,1,1,false);
        assert_eq!(w.dv_list(0)[0].sqref,"A4");
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("$D$1:$D$2"));
        assert_eq!(w.dv_list_values(0,4,1),vec!["west","north"]);
        assert!(w.validate_input(0,4,1,"north").is_ok());
        w.model.delete_rows(0,2,1).unwrap();
        w.dv_adjust_ranges(0,true,2,1,false);
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("$D$1:$D$1"));
        assert_eq!(w.dv_list_values(0,3,1),vec!["west"]);
        w.model.delete_rows(0,1,1).unwrap();
        w.dv_adjust_ranges(0,true,1,1,false);
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("#REF!"),"only a fully deleted source breaks");
        let mut columns=rule(DvKind::List,"$F:$G");columns.sqref="A1".into();
        w.dv_add(0,columns).unwrap();
        w.dv_adjust_ranges(0,false,6,1,false);
        assert_eq!(w.dv_at(0,1,1).unwrap().formula1.as_deref(),Some("$F:$F"));
        w.dv_adjust_ranges(0,true,1,1,true);
        assert_eq!(w.dv_at(0,2,1).unwrap().formula1.as_deref(),Some("$F:$F"));
    }

    #[test]
    fn deleting_a_custom_rules_first_row_keeps_its_relative_formula() {
        let mut w=Workbook::new("dv anchor delete");
        let mut odd=rule(DvKind::Custom,"ISODD(A2)");odd.sqref="A2:A5".into();
        w.dv_add(0,odd).unwrap();
        w.model.delete_rows(0,2,1).unwrap();
        w.dv_adjust_ranges(0,true,2,1,false);
        assert_eq!(w.dv_list(0)[0].sqref,"A2:A4");
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("ISODD(A2)"));
        assert!(w.validate_input(0,3,1,"5").is_ok());
        assert!(w.validate_input(0,3,1,"6").is_err());
    }

    #[test]
    fn renaming_or_deleting_a_sheet_keeps_imported_rules_on_the_right_sheet() {
        let mut w=Workbook::new("foreign rename");
        w.model.new_sheet().unwrap();
        let mut pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        for (index,(_,part)) in crate::preserve::sheet_parts(&pkg,&main).into_iter().enumerate() {
            let list=if index==0 {"\"red,blue\""} else {"\"east,west\""};
            let xml=pkg.text(&part).unwrap().replace("</worksheet>",&format!(r#"<dataValidations count="1"><dataValidation type="list" showErrorMessage="1" sqref="A1:A4"><formula1>{list}</formula1></dataValidation></dataValidations></worksheet>"#));
            pkg.put(&part,xml,None);
        }
        let bytes=pkg.write();
        let mut w=Workbook::open(&bytes,FileKind::Xlsx,"foreign rename").unwrap();
        w.rename_sheet(0,"Renamed").unwrap();
        let back=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"renamed back").unwrap();
        assert_eq!(back.sheet_names(),vec!["Renamed","Sheet2"]);
        assert!(back.validate_input(0,1,1,"red").is_ok()&&back.validate_input(0,1,1,"green").is_err(),"renamed sheet lost its rules");
        assert!(back.validate_input(1,1,1,"west").is_ok());
        // A sheet that later takes an old name starts without the old rules.
        w.model.new_sheet().unwrap();
        w.rename_sheet(2,"Sheet1").unwrap();
        w.delete_sheet(1).unwrap();
        w.model.new_sheet().unwrap();
        w.rename_sheet(2,"Sheet2").unwrap();
        let back=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"reused names").unwrap();
        assert_eq!(back.sheet_names(),vec!["Renamed","Sheet1","Sheet2"]);
        assert_eq!(back.dv_list(0).len(),1);
        assert!(back.dv_list(1).is_empty()&&back.dv_list(2).is_empty(),"{:?}",back.validations);
    }

    #[test]
    fn clipping_a_rule_moves_relative_formula_references_with_its_anchor() {
        let mut w=Workbook::new("dv rebase");
        let mut odd=rule(DvKind::Custom,"ISODD(A1)");odd.sqref="A1:A4".into();
        w.dv_add(0,odd).unwrap();
        w.select((2,1),(2,1));
        let clip=w.copy().unwrap();
        w.select((5,3),(5,3));
        w.paste(Some(&clip),&clip.csv,false).unwrap();
        assert_eq!(w.dv_at(0,5,3).unwrap().formula1.as_deref(),Some("ISODD(C5)"));
        assert!(w.validate_input(0,5,3,"3").is_ok());
        assert!(w.validate_input(0,5,3,"4").is_err());
        w.select((1,1),(2,1));
        assert_eq!(w.dv_clear_selection(),1);
        assert_eq!(w.dv_at(0,3,1).unwrap().sqref,"A3:A4");
        assert_eq!(w.dv_at(0,3,1).unwrap().formula1.as_deref(),Some("ISODD(A3)"));
        let mut cover=rule(DvKind::Any,"");cover.formula1=None;cover.sqref="A3".into();
        w.dv_add(0,cover).unwrap();
        assert_eq!(w.dv_at(0,4,1).unwrap().formula1.as_deref(),Some("ISODD(A4)"));
        assert!(w.validate_input(0,4,1,"7").is_ok());
    }

    #[test]
    fn custom_formulas_and_bounds_evaluate_in_the_validated_cell() {
        let mut w=Workbook::new("dv context");
        w.model.set_user_input(0,1,1,"seed").unwrap();
        let mut first=rule(DvKind::Custom,"ROW()=1");first.sqref="A1".into();
        w.dv_add(0,first).unwrap();
        assert!(w.validate_input(0,1,1,"x").is_ok(),"ROW() is the validated cell's row");
        let mut upper=rule(DvKind::Custom,"AND(ROW()<4,COLUMN()=2)");upper.sqref="B2:B5".into();
        w.dv_add(0,upper).unwrap();
        assert!(w.validate_input(0,3,2,"x").is_ok());
        assert!(w.validate_input(0,4,2,"x").is_err());
        for (row,low,high) in [(1,"1","2"),(2,"10","20"),(3,"100","200")] {
            w.model.set_user_input(0,row,4,low).unwrap();
            w.model.set_user_input(0,row,5,high).unwrap();
        }
        w.model.evaluate();
        let mut between=rule(DvKind::Whole,"D1");between.sqref="C1:C3".into();between.formula2=Some("E1".into());
        w.dv_add(0,between).unwrap();
        assert!(w.validate_input(0,2,3,"15").is_ok(),"bounds follow the validated row");
        assert!(w.validate_input(0,2,3,"2").is_err());
        assert!(w.validate_input(0,3,3,"150").is_ok());
    }

    #[test]
    fn text_length_counts_the_evaluated_value() {
        let mut w=Workbook::new("dv text length");
        let mut one=rule(DvKind::TextLength,"1");one.operator=DvOperator::Equal;one.sqref="A1".into();
        w.dv_add(0,one).unwrap();
        assert!(w.validate_input(0,1,1,"=1+1").is_ok(),"=1+1 is 2: one character");
        assert!(w.validate_input(0,1,1,"x").is_ok());
        assert!(w.validate_input(0,1,1,"xy").is_err());
        let mut two=rule(DvKind::TextLength,"2");two.operator=DvOperator::Equal;two.sqref="B1".into();
        w.dv_add(0,two).unwrap();
        assert!(w.validate_input(0,1,2,"=1000000").is_err(),"=1000000 has seven digits");
        assert!(w.validate_input(0,1,2,"=10*2").is_ok());
        assert!(w.validate_input(0,1,2,"'12").is_ok());
        let mut four=rule(DvKind::TextLength,"4");four.operator=DvOperator::Equal;four.sqref="C1".into();
        w.dv_add(0,four).unwrap();
        assert!(w.validate_input(0,1,3,"=1=1").is_ok(),"TRUE has four characters");
    }

    #[test]
    fn choosing_a_list_item_keeps_text_the_input_parser_would_retype() {
        let mut w=Workbook::new("dv choice");
        let mut codes=rule(DvKind::List,"\"001,002\"");codes.sqref="A1".into();codes.show_error=true;
        w.dv_add(0,codes).unwrap();
        assert!(w.validate_input(0,1,1,"001").is_err(),"typed 001 becomes the number 1");
        let input=w.dv_choice_input(0,1,1,"001");
        assert_eq!(input,"'001");
        assert!(w.validate_input(0,1,1,&input).is_ok());
        w.model.set_user_input(0,1,1,&input).unwrap();
        w.model.evaluate();
        assert_eq!(w.model.get_formatted_cell_value(0,1,1).unwrap(),"001");
        let mut numbers=rule(DvKind::List,"\"1,2\"");numbers.sqref="B1".into();
        w.dv_add(0,numbers).unwrap();
        assert_eq!(w.dv_choice_input(0,1,2,"2"),"2","items that survive typing are entered as typed");
    }

    #[test]
    fn date1904_validation_bounds_move_to_the_1900_epoch() {
        let mut w=Workbook::new("dv 1904");
        let mut date=rule(DvKind::Date,"43830");date.operator=DvOperator::Equal;date.sqref="A1".into();
        w.dv_add(0,date).unwrap();
        let mut whole=rule(DvKind::Whole,"43830");whole.operator=DvOperator::Equal;whole.sqref="B1".into();
        w.dv_add(0,whole).unwrap();
        let mut pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let xml=crate::preserve::set_child(&pkg.text(&main).unwrap(),"workbookPr",crate::preserve::BOOK_ORDER,Some("<workbookPr date1904=\"1\"/>"));
        pkg.put(&main,xml,None);
        let w=Workbook::open(&pkg.write(),FileKind::Xlsx,"dv 1904").unwrap();
        assert!(w.date1904_converted);
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("45292"),"1904 serial 43830 is 2024-01-01");
        assert_eq!(w.dv_list(0)[1].formula1.as_deref(),Some("43830"),"only date bounds are serials");
        assert!(w.validate_input(0,1,1,"2024-01-01").is_ok());
        let back=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"dv 1904 back").unwrap();
        assert!(!back.date1904_converted);
        assert_eq!(back.dv_list(0)[0].formula1.as_deref(),Some("45292"));
        assert!(back.validate_input(0,1,1,"2024-01-01").is_ok());
    }
}
