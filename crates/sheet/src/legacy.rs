//! Read-only input from formats IronCalc cannot load: .xls / .et (BIFF8),
//! .xlsb and .ods, through calamine. Values and formulas come across; for
//! BIFF8 input [`crate::xls_styles`] also re-reads the CFB stream for cell
//! styles (fonts, fills, borders, alignment, number formats) and column
//! widths, since calamine reads none of those on .xls.

use crate::{Error, Workbook};
use calamine::{Data, Reader, open_workbook_auto_from_rs};
use pureoffice_opc::FileKind;

pub fn read(w: &mut Workbook, bytes: &[u8], kind: FileKind) -> Result<(), Error> {
    let mut book = open_workbook_auto_from_rs(std::io::Cursor::new(bytes.to_vec())).map_err(|e| Error::Corrupt(format!("{} ({e})", kind.ext())))?;
    let names = book.sheet_names().to_vec();
    w.model.pause_evaluation();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            w.model.new_sheet().map_err(Error::Corrupt)?;
        }
        let _ = w.model.rename_sheet(i as u32, name);
        let sheet = i as u32;
        if let Ok(range) = book.worksheet_range(name) {
            let (r0, c0) = range.start().unwrap_or((0, 0));
            for (r, row) in range.rows().enumerate() {
                for (c, v) in row.iter().enumerate() {
                    let input = match v {
                        Data::Empty => continue,
                        Data::String(s) => crate::csv::cell_input(s),
                        Data::Float(f) => f.to_string(),
                        Data::Int(n) => n.to_string(),
                        Data::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
                        Data::DateTime(d) => d.as_f64().to_string(),
                        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
                        Data::Error(e) => format!("{e}"),
                    };
                    w.model.set_user_input(sheet, (r0 as usize + r) as i32 + 1, (c0 as usize + c) as i32 + 1, &input).map_err(Error::Corrupt)?;
                }
            }
        }
        // Formulas overwrite the cached values where calamine has them.
        if let Ok(f) = book.worksheet_formula(name) {
            let (r0, c0) = f.start().unwrap_or((0, 0));
            for (r, row) in f.rows().enumerate() {
                for (c, s) in row.iter().enumerate() {
                    if !s.is_empty() {
                        let s = if kind == FileKind::Ods { s.clone() } else { swap_gt(s) };
                        let _ = w.model.set_user_input(sheet, (r0 as usize + r) as i32 + 1, (c0 as usize + c) as i32 + 1, &format!("={s}"));
                    }
                }
            }
        }
    }
    w.model.resume_evaluation();
    w.model.evaluate();
    if matches!(kind, FileKind::Xls | FileKind::Et) {
        crate::xls_styles::apply(w, bytes)?;
    }
    Ok(())
}

/// calamine's BIFF8 / BIFF12 decoders name PtgGe (0x0C) `>` and PtgGt
/// (0x0D) `>=` (MS-XLS 2.5.198.55 / .56 say the reverse), so every `>` and
/// `>=` they print, outside string literals, is the other one.
fn swap_gt(f: &str) -> String {
    let mut out = String::with_capacity(f.len());
    let mut chars = f.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                out.push(c);
            }
            '>' if !quoted && out.ends_with('<') => out.push('>'),
            '>' if !quoted => {
                if chars.peek() == Some(&'=') {
                    chars.next();
                    out.push('>');
                } else {
                    out.push_str(">=");
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn swaps_calamines_comparisons() {
        assert_eq!(super::swap_gt(r#"IF(A1>=1,">",A2>B2)"#), r#"IF(A1>1,">",A2>=B2)"#);
        assert_eq!(super::swap_gt("A1<>B1"), "A1<>B1");
        assert_eq!(super::swap_gt("A1<=B1"), "A1<=B1");
    }
}
