//! Read-only input from formats IronCalc cannot load: .xls / .et (BIFF8),
//! .xlsb and .ods, through calamine. Values, formulas and BIFF8 merged ranges come across; for
//! BIFF8 input [`crate::xls_styles`] also re-reads the CFB stream for cell
//! styles (fonts, fills, borders, alignment, number formats) and column
//! widths, since calamine reads none of those on .xls.

use crate::{Error, Workbook};
use crate::calc::types::{Cell, MergedCell};
use calamine::{Data, Reader, open_workbook_auto_from_rs};
use pureoffice_opc::FileKind;

pub fn read(w: &mut Workbook, bytes: &[u8], kind: FileKind) -> Result<(), Error> {
    let mut book = open_workbook_auto_from_rs(std::io::Cursor::new(bytes.to_vec())).map_err(|e| Error::Corrupt(format!("{} ({e})", kind.ext())))?;
    let names = book.sheet_names().to_vec();
    let mut merged_sheets=vec![];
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
                        Data::DateTime(d) => (d.as_f64() + if d.is_1904() && d.is_datetime() { crate::date_system::EPOCH_GAP } else { 0. }).to_string(),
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
        let mut merges:Vec<MergedCell>=vec![];
        if matches!(kind,FileKind::Xls|FileKind::Et) && let calamine::Sheets::Xls(xls)=&book {
            for range in xls.merge_cells_by_sheet_name(name).map_err(|e|Error::Corrupt(e.to_string()))? {
                let ((r0,c0),(r1,c1))=(range.start,range.end);
                if r1<r0 || c1<c0 || r1>65535 || c1>255 || (r0==r1 && c0==c1) {continue;}
                let (row,column,height,width)=(r0 as i32+1,c0 as i32+1,(r1-r0+1) as i32,(c1-c0+1) as i32);
                if !merges.iter().any(|m|m.intersects(row,column,width,height)) {merges.push(MergedCell {row,column,height,width});}
            }
        }
        merged_sheets.push(merges);
    }
    w.model.resume_evaluation();
    if matches!(kind, FileKind::Xls | FileKind::Et) {
        crate::xls_styles::apply(w, bytes)?;
        // XF painting must precede merges: selecting a covered cell snaps to its anchor.
        let defined=if let calamine::Sheets::Xls(xls)=&book {xls.defined_names_with_scope().to_vec()} else {vec![]};
        if merged_sheets.iter().any(|m|!m.is_empty()) || !defined.is_empty() {
            let mut workbook=w.model.get_model().workbook.clone();
            for n in defined {
                let sheet_id=match n.scope {Some(i)=>Some(workbook.worksheets.get(i).ok_or_else(||Error::Corrupt("Invalid XLS name scope".into()))?.sheet_id),None=>None};
                workbook.defined_names.push(crate::calc::types::DefinedName {name:n.name,formula:n.formula,sheet_id});
            }
            for (worksheet,merges) in workbook.worksheets.iter_mut().zip(merged_sheets) {
                let covered:Vec<_>=worksheet.sheet_data.cells().filter(|(r,c,_)|merges.iter().any(|m|(*r,*c)!=(m.row,m.column) && *r>=m.row && *r<=m.last_row() && *c>=m.column && *c<=m.last_column())).map(|(r,c,_)|(r,c)).collect();
                for (r,c) in covered {if let Some(cell)=worksheet.sheet_data.cell_mut(r,c) {*cell=Cell::EmptyCell {s:cell.get_style()};}}
                worksheet.merged_cells=merges;
            }
            w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(workbook,crate::LANG).map_err(Error::Corrupt)?);
        }
        if let calamine::Sheets::Xls(xls)=&book {
            let (filters_lost,conditional_lost)=crate::xls_rules::read(w,xls)?;
            if let crate::Source::Legacy {filters_lost:f,conditional_lost:c}=&mut w.source {*f=filters_lost;*c=conditional_lost;}
        }
    }
    w.model.evaluate();
    Ok(())
}

/// calamine's BIFF8 / BIFF12 decoders name PtgGe (0x0C) `>` and PtgGt
/// (0x0D) `>=` (MS-XLS 2.5.198.55 / .56 say the reverse), so every `>` and
/// `>=` they print, outside quoted sheet names and string literals, is the other one.
pub(crate) fn swap_gt(f: &str) -> String {
    let mut out = String::with_capacity(f.len());
    let mut chars = f.chars().peekable();
    let mut quote = None;
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if c == q {
                if chars.peek() == Some(&q) {
                    out.push(chars.next().unwrap());
                } else {
                    quote = None;
                }
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                out.push(c);
            }
            '>' if out.ends_with('<') => out.push('>'),
            '>' => {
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
        assert_eq!(
            super::swap_gt(r#"IF('数据 O''Brien>2025'!A1>=1,"a"" > b",A2>B2)"#),
            r#"IF('数据 O''Brien>2025'!A1>1,"a"" > b",A2>=B2)"#
        );
        assert_eq!(super::swap_gt("A1<>B1"), "A1<>B1");
        assert_eq!(super::swap_gt("A1<=B1"), "A1<=B1");
    }
}
