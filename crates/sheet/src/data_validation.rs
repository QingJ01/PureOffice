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
    if let Some(range) = crate::autofilter::ref_range(&token) { return Some(range); }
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
    let delimiter = |c: u8| matches!(c, b'=' | b'+' | b'-' | b'*' | b'/' | b'^' | b'&' | b'(' | b')' | b'<' | b'>' | b',' | b';' | b':' | b'%' | b'{' | b'}' | b'[' | b']' | b' ' | b'\t' | b'\r' | b'\n');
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

fn scratch_cell(wb: &UserModel<'_>, sheet: u32) -> (i32, i32) {
    let (mut row, mut col) = wb.get_model().workbook.worksheet(sheet).map(|ws| {
        let d = ws.dimension();
        (d.max_row.saturating_add(1), d.max_column.saturating_add(1))
    }).unwrap_or((1, 1));
    row = row.clamp(1, 1_048_576);
    col = col.clamp(1, 16384);
    (row, col)
}

fn eval_operand(model: &mut UserModel<'_>, sheet: u32, operand: &str) -> Option<CellValue> {
    let body = operand.trim().strip_prefix('=').unwrap_or(operand.trim());
    if body.is_empty() { return None; }
    let (row, col) = scratch_cell(model, sheet);
    model.set_user_input(sheet, row, col, &format!("={body}")).ok()?;
    model.evaluate();
    model.get_model().get_cell_value_by_index(sheet, row, col).ok()
}

fn eval_number(model: &mut UserModel<'_>, sheet: u32, operand: Option<&str>) -> Option<f64> {
    number(&eval_operand(model, sheet, operand?)?)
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

fn insert_axis(start: i32, end: i32, at: i32, count: i32) -> (i32, i32) {
    if end < at { (start, end) } else if start >= at { (start + count, end + count) } else { (start, end + count) }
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

fn adjust_sqref(sqref: &str, rows: bool, at: i32, count: i32, insert: bool) -> String {
    sqref.split_whitespace().filter_map(|token| {
        let Some((r1, c1, r2, c2)) = ref_token(token) else { return Some(token.to_string()); };
        let range = if rows {
            if insert { let (a, b) = insert_axis(r1, r2, at, count); Some((a, c1, b, c2)) } else { delete_axis(r1, r2, at, count).map(|(a, b)| (a, c1, b, c2)) }
        } else if insert { let (a, b) = insert_axis(c1, c2, at, count); Some((r1, a, r2, b)) } else { delete_axis(c1, c2, at, count).map(|(a, b)| (r1, a, r2, b)) };
        range.map(range_reference)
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

fn adjusted_axis(pos: i32, at: i32, count: i32, insert: bool) -> Option<i32> {
    if insert {
        Some(if pos >= at { pos + count } else { pos })
    } else if pos < at {
        Some(pos)
    } else if pos < at + count {
        None
    } else {
        Some(pos - count)
    }
}

/// Rewrite ordinary A1 references in a validation formula after a structural
/// row/column insertion or deletion. Unlike copy shifting, absolute markers
/// do not pin a reference here: `$B$2` really moves when rows/columns are
/// inserted before it. Strings and quoted sheet names are left untouched.
fn adjust_formula_references(formula: &str, rows: bool, at: i32, count: i32, insert: bool) -> String {
    let body = formula.trim().strip_prefix('=').unwrap_or(formula.trim());
    let b = body.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'$';
    let mut out = Vec::with_capacity(body.len() + 8);
    let (mut i, mut in_str, mut in_quote) = (0, false, false);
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
        if in_quote {
            out.push(c);
            if c == b'\'' {
                in_quote = b.get(i + 1) == Some(&b'\'');
                if in_quote { out.push(b'\''); i += 1; }
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => { in_str = true; out.push(c); i += 1; }
            b'\'' => { in_quote = true; out.push(c); i += 1; }
            b'A'..=b'Z' | b'a'..=b'z' | b'$' => {
                let prev = if i == 0 { 0 } else { b[i - 1] };
                if is_ident(prev) || prev == b']' { out.push(c); i += 1; continue; }
                let mut j = i;
                let abs_c = b[j] == b'$';
                if abs_c { j += 1; }
                let cs = j;
                while j < b.len() && b[j].is_ascii_alphabetic() { j += 1; }
                let letters = j - cs;
                let abs_r = j < b.len() && b[j] == b'$';
                if abs_r { j += 1; }
                let rs = j;
                while j < b.len() && b[j].is_ascii_digit() { j += 1; }
                let digits = j - rs;
                if !(1..=3).contains(&letters) || digits == 0 || b.get(j).is_some_and(|&n| is_ident(n) || n == b'(') {
                    out.push(c); i += 1; continue;
                }
                let mut col = 0i32;
                for &l in &body.as_bytes()[cs..cs + letters] { col = col * 26 + (l.to_ascii_uppercase() - b'A') as i32 + 1; }
                let Ok(row) = body[rs..rs + digits].parse::<i32>() else { out.push(c); i += 1; continue; };
                if col > 16_384 || row > 1_048_576 { out.push(c); i += 1; continue; }
                let (new_row, new_col) = if rows {
                    (adjusted_axis(row, at, count, insert), Some(col))
                } else {
                    (Some(row), adjusted_axis(col, at, count, insert))
                };
                if let (Some(row), Some(col)) = (new_row, new_col) {
                    if abs_c { out.push(b'$'); }
                    out.extend_from_slice(column_name(col).as_bytes());
                    if abs_r { out.push(b'$'); }
                    out.extend_from_slice(row.to_string().as_bytes());
                } else {
                    out.extend_from_slice(b"#REF!");
                }
                i = j;
            }
            _ => { out.push(c); i += 1; }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| body.to_string())
}

fn shift_sqref(sqref: &str, dr: i32, dc: i32) -> String {
    sqref.split_whitespace().map(|token| {
        let Some((r1, c1, r2, c2)) = ref_token(token) else { return token.to_string(); };
        range_reference((r1 + dr, c1 + dc, r2 + dr, c2 + dc))
    }).collect::<Vec<_>>().join(" ")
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
        rule.sqref = subtract_sqref_many(&rule.sqref, sqref);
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
            rule.sqref = sqref;
            (!rule.sqref.is_empty()).then_some(rule)
        }).collect();
        if affected > 0 {
            self.validations.insert(name.clone(), kept);
            self.validation_dirty.insert(name);
        }
        affected
    }

    /// Adjust validation ranges after a row/column insertion or deletion on
    /// this sheet. Unparseable foreign tokens do not block the rest; a rule
    /// whose ranges were all deleted is removed.
    pub fn dv_adjust_ranges(&mut self, sheet: u32, rows: bool, at: i32, count: i32, insert: bool) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let Some(rules) = self.validations.get(&name).cloned() else { return };
        let mut changed = false;
        let rules = rules.into_iter().filter_map(|mut rule| {
            let sqref = adjust_sqref(&rule.sqref, rows, at, count, insert);
            if sqref != rule.sqref { changed = true; }
            rule.sqref = sqref;
            for slot in [&mut rule.formula1,&mut rule.formula2] {
                if let Some(formula)=slot.as_deref() {
                    let adjusted=adjust_formula_references(formula,rows,at,count,insert);
                    if adjusted!=formula {changed=true;*slot=Some(adjusted);}
                }
            }
            (!rule.sqref.is_empty()).then_some(rule)
        }).collect::<Vec<_>>();
        if changed {
            self.validations.insert(name.clone(), rules);
            self.validation_dirty.insert(name);
        }
    }

    /// Validation rules intersecting a copied range, clipped to exactly the
    /// copied cells. Coordinates remain source-sheet coordinates; paste shifts
    /// them by the copy→paste delta.
    pub(crate) fn dv_clip(&self, sheet: u32, copy_range: (i32, i32, i32, i32)) -> Vec<DataValidation> {
        self.dv_list(sheet).into_iter().filter_map(|mut rule| {
            let sqref = sqref_ranges(&rule.sqref).into_iter().filter_map(|range| intersect_range(range, copy_range)).map(range_reference).collect::<Vec<_>>().join(" ");
            if sqref.is_empty() { None } else { rule.sqref = sqref; Some(rule) }
        }).collect()
    }

    /// Apply copied validation to a paste target. A normal paste first clears
    /// validation in exactly the pasted rectangle (copying cells with no
    /// validation clears it too), then inserts shifted clipped copies. `cut`
    /// also removes the copied source pieces, completing the move.
    pub(crate) fn dv_paste(&mut self, target_sheet: u32, source_sheet: u32, source_range: (i32, i32, i32, i32), anchor: (i32, i32), copied: &[DataValidation], cut: bool) {
        let width = source_range.3 - source_range.1 + 1;
        let height = source_range.2 - source_range.0 + 1;
        let target = (anchor.0, anchor.1, anchor.0 + height - 1, anchor.1 + width - 1);
        let mut dirty = vec![];
        if let Some(name) = self.sheet_name(target_sheet) {
            let rules = self.validations.get(&name).cloned().unwrap_or_default().into_iter().filter_map(|mut rule| {
                let sqref = subtract_sqref(&rule.sqref, target);
                if sqref.is_empty() { None } else { rule.sqref = sqref; Some(rule) }
            }).collect::<Vec<_>>();
            self.validations.insert(name.clone(), rules);
            dirty.push(name);
        }
        if cut && let Some(name) = self.sheet_name(source_sheet) {
            let rules = self.validations.get(&name).cloned().unwrap_or_default().into_iter().filter_map(|mut rule| {
                let sqref = subtract_sqref(&rule.sqref, source_range);
                if sqref.is_empty() { None } else { rule.sqref = sqref; Some(rule) }
            }).collect::<Vec<_>>();
            self.validations.insert(name.clone(), rules);
            dirty.push(name);
        }
        if !copied.is_empty() && let Some(name) = self.sheet_name(target_sheet) {
            let (dr, dc) = (anchor.0 - source_range.0, anchor.1 - source_range.1);
            let mut rules = self.validations.get(&name).cloned().unwrap_or_default();
            for copied_rule in copied {
                let mut rule = copied_rule.clone();
                rule.sqref = shift_sqref(&rule.sqref, dr, dc);
                if dr != 0 || dc != 0 {
                    for slot in [&mut rule.formula1,&mut rule.formula2] {
                        if let Some(formula)=slot.as_deref().map(str::trim).filter(|formula|!formula.is_empty()) {
                            let body=formula.strip_prefix('=').unwrap_or(formula);
                            *slot=Some(crate::shift_formula(&format!("={body}"),dr,dc).trim_start_matches('=').to_string());
                        }
                    }
                }
                rules.push(rule);
            }
            self.validations.insert(name.clone(), rules);
            dirty.push(name);
        }
        for name in dirty { self.validation_dirty.insert(name); }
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
        let pass = match rule.kind {
            DvKind::Any => true,
            DvKind::Whole | DvKind::Decimal | DvKind::Date | DvKind::Time | DvKind::TextLength => {
                let first = eval_number(&mut sim, sheet, rule.formula1.as_deref());
                let second = if rule.operator.needs_two() { eval_number(&mut sim, sheet, rule.formula2.as_deref()) } else { None };
                let subject = if rule.kind == DvKind::TextLength {
                    match &value {
                        CellValue::String(s) => s.chars().count() as f64,
                        _ => text.trim_start_matches('\'').chars().count() as f64,
                    }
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
            DvKind::Custom => {
                let Some(formula) = rule.formula1.as_deref() else { return Err(validation_message(&rule)); };
                let anchor = sqref_ranges(&rule.sqref).first().copied().unwrap_or((row, column, row, column));
                let shifted = crate::shift_formula(&format!("={}", formula.trim().strip_prefix('=').unwrap_or(formula.trim())), row - anchor.0, column - anchor.1);
                if shifted.contains("#REF!") { false } else {
                    let (sr, sc) = scratch_cell(&sim, sheet);
                    if sim.set_user_input(sheet, sr, sc, &shifted).is_err() { false } else {
                        sim.evaluate();
                        match sim.get_model().get_cell_value_by_index(sheet, sr, sc) {
                            Ok(CellValue::Boolean(b)) => b,
                            Ok(CellValue::Number(n)) => n != 0.,
                            _ => false,
                        }
                    }
                }
            }
        };
        if pass { Ok(()) } else { Err(validation_message(&rule)) }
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
        assert_eq!(w.dv_list(0)[0].formula1.as_deref(),Some("#REF!"));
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
}
