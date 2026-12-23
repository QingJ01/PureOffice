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
    let defer_xls_epoch=matches!(kind,FileKind::Xls|FileKind::Et);
    let xls_date1904=defer_xls_epoch&&matches!(&book,calamine::Sheets::Xls(xls) if xls.has_1904_epoch());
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
                        Data::DateTime(d) => (d.as_f64() + if !defer_xls_epoch && d.is_1904() && d.is_datetime() { crate::date_system::EPOCH_GAP } else { 0. }).to_string(),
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
    // Hidden sheets (BOUNDSHEET hsState); one sheet always stays visible.
    let hidden:Vec<u32>=book.sheets_metadata().iter().enumerate().filter(|(_,s)|s.visible!=calamine::SheetVisible::Visible).map(|(i,_)|i as u32).collect();
    if hidden.len()<names.len() {for i in hidden {let _=w.model.hide_sheet(i);}}
    if let Some(&first)=w.visible_sheets().first() {let _=w.model.set_selected_sheet(first);}
    w.model.evaluate();
    if xls_date1904 {crate::date_system::shift_dates(w);w.date1904_converted=true;}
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
    use super::*;
    use crate::calc::cell::CellValue;
    use std::io::{Cursor,Read,Write};

    fn number(wb:&Workbook,sheet:u32,row:i32,column:i32)->f64 {
        match wb.model.get_model().get_cell_value_by_index(sheet,row,column).unwrap() {CellValue::Number(n)=>n,other=>panic!("expected numeric cell, got {other:?}")}
    }

    fn format(wb:&mut Workbook,sheet:u32,row:i32,column:i32,num_fmt:&str) {
        let mut area=wb.area();area.sheet=sheet;area.row=row;area.column=column;area.width=1;area.height=1;wb.model.update_range_style(&area,"num_fmt",num_fmt).unwrap();
    }

    fn xls_fixture()->Vec<u8> {
        let mut wb=Workbook::new("legacy 1904");
        for (column,value) in [(1,"43844"),(2,"43844"),(3,"0.5"),(4,"0.5"),(5,"43844.5"),(6,"=A1+1"),(7,"=A1+C1"),(8,"=43844+1"),(9,"=C1+0.25")] {wb.model.set_user_input(0,1,column,value).unwrap();}
        wb.model.new_sheet().unwrap();
        for (column,value) in [(1,"43844"),(2,"0.5"),(3,"=A1+1")] {wb.model.set_user_input(1,1,column,value).unwrap();}
        for (sheet,column,num_fmt) in [(0,1,"yyyy-mm-dd"),(0,3,"h:mm"),(0,4,"[h]:mm"),(0,5,"yyyy-mm-dd h:mm"),(0,6,"yyyy-mm-dd"),(0,7,"yyyy-mm-dd h:mm"),(0,8,"yyyy-mm-dd"),(0,9,"h:mm"),(1,1,"yyyy-mm-dd"),(1,2,"h:mm"),(1,3,"yyyy-mm-dd")] {format(&mut wb,sheet,1,column,num_fmt);}
        wb.model.evaluate();wb.save(FileKind::Xls).unwrap()
    }

    fn workbook_stream(bytes:&[u8])->Vec<u8> {
        let mut cfb=cfb::CompoundFile::open(Cursor::new(bytes.to_vec())).unwrap();let mut stream=vec![];cfb.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();stream
    }

    fn date_mode(bytes:&[u8])->u16 {
        let stream=workbook_stream(bytes);let mut at=0;
        while at+4<=stream.len() {let id=u16::from_le_bytes(stream[at..at+2].try_into().unwrap());let len=u16::from_le_bytes(stream[at+2..at+4].try_into().unwrap()) as usize;assert!(at+4+len<=stream.len());if id==0x0022 {assert_eq!(len,2);return u16::from_le_bytes(stream[at+4..at+6].try_into().unwrap());}at+=4+len;}
        panic!("missing BIFF DateMode record")
    }

    fn with_date_mode(bytes:&[u8],from:u16,to:u16)->Vec<u8> {
        let mut cfb=cfb::CompoundFile::open(Cursor::new(bytes.to_vec())).unwrap();let mut stream=vec![];cfb.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();let original_len=stream.len();let mut at=0;let mut found=false;
        while at+4<=stream.len() {let id=u16::from_le_bytes(stream[at..at+2].try_into().unwrap());let len=u16::from_le_bytes(stream[at+2..at+4].try_into().unwrap()) as usize;assert!(at+4+len<=stream.len());if id==0x0022 {assert_eq!(len,2);assert_eq!(u16::from_le_bytes(stream[at+4..at+6].try_into().unwrap()),from);stream[at+4..at+6].copy_from_slice(&to.to_le_bytes());found=true;break;}at+=4+len;}
        assert!(found);assert_eq!(stream.len(),original_len);cfb.open_stream("/Workbook").unwrap().write_all(&stream).unwrap();cfb.flush().unwrap();cfb.into_inner().into_inner()
    }

    fn with_1904_date_mode(bytes:&[u8])->Vec<u8> {with_date_mode(bytes,0,1)}

    fn assert_legacy_values(wb:&Workbook,converted:bool) {
        let gap=if converted {1462.} else {0.};
        for (sheet,row,column,value) in [(0,1,1,43844.+gap),(0,1,2,43844.),(0,1,3,0.5),(0,1,4,0.5),(0,1,5,43844.5+gap),(0,1,6,43845.+gap),(0,1,7,43844.5+gap),(0,1,8,43845.),(0,1,9,0.75),(1,1,1,43844.+gap),(1,1,2,0.5),(1,1,3,43845.+gap)] {assert_eq!(number(wb,sheet,row,column),value,"sheet={sheet} cell={row}:{column}");}
        assert_eq!(wb.model.get_cell_content(0,1,6).unwrap(),"=A1+1");assert_eq!(wb.model.get_cell_content(0,1,7).unwrap(),"=A1+C1");assert_eq!(wb.model.get_cell_content(0,1,8).unwrap(),"=43844+1");assert_eq!(wb.model.get_cell_content(0,1,9).unwrap(),"=C1+0.25");
        assert_eq!(wb.model.get_formatted_cell_value(0,1,1).unwrap(),if converted {"2024-01-15"} else {"2020-01-14"});
        assert_eq!(wb.model.get_formatted_cell_value(0,1,3).unwrap(),"12:00");assert_eq!(wb.model.get_formatted_cell_value(0,1,4).unwrap(),"12:00");
        assert_eq!(wb.model.get_formatted_cell_value(0,1,5).unwrap(),if converted {"2024-01-15 12:00"} else {"2020-01-14 12:00"});
        assert_eq!(wb.model.get_formatted_cell_value(0,1,6).unwrap(),if converted {"2024-01-16"} else {"2020-01-15"});
        assert_eq!(wb.model.get_formatted_cell_value(0,1,7).unwrap(),if converted {"2024-01-15 12:00"} else {"2020-01-14 12:00"});
        assert_eq!(wb.model.get_formatted_cell_value(0,1,8).unwrap(),"2020-01-15");assert_eq!(wb.model.get_formatted_cell_value(0,1,9).unwrap(),"18:00");
        assert_eq!(wb.model.get_formatted_cell_value(1,1,1).unwrap(),if converted {"2024-01-15"} else {"2020-01-14"});
        assert_eq!(wb.model.get_formatted_cell_value(1,1,2).unwrap(),"12:00");
        assert_eq!(wb.model.get_formatted_cell_value(1,1,3).unwrap(),if converted {"2024-01-16"} else {"2020-01-15"});
    }

    fn assert_external_xlwt_values(wb:&Workbook,converted:bool) {
        let gap=if converted {1462.} else {0.};
        for sheet in 0..2 {
            for (row,value) in [(2,0.+gap),(3,1.+gap)] {assert_eq!(number(wb,sheet,row,1),value,"sheet={sheet} row={row}");}
            for (column,value) in [(1,43844.+gap),(2,43844.5+gap),(3,0.5),(4,1.5)] {assert_eq!(number(wb,sheet,4,column),value,"sheet={sheet} col={column}");}
            assert_eq!(number(wb,sheet,4,5),43844.,"ordinary number format must not shift");
            assert_eq!(wb.model.get_cell_style(sheet,2,1).unwrap().num_fmt,"yyyy-mm-dd");
            assert_eq!(wb.model.get_cell_style(sheet,3,1).unwrap().num_fmt,"yyyy-mm-dd");
            assert_eq!(wb.model.get_cell_style(sheet,4,1).unwrap().num_fmt,"yyyy-mm-dd");
            assert_eq!(wb.model.get_cell_style(sheet,4,2).unwrap().num_fmt,"yyyy-mm-dd h:mm");
            assert_eq!(wb.model.get_cell_style(sheet,4,3).unwrap().num_fmt,"h:mm");
            assert_eq!(wb.model.get_cell_style(sheet,4,4).unwrap().num_fmt,"[h]:mm");
            assert_eq!(wb.model.get_cell_style(sheet,4,5).unwrap().num_fmt,"0");
            assert_eq!(wb.model.get_formatted_cell_value(sheet,4,1).unwrap(),if converted {"2024-01-15"} else {"2020-01-14"});
            assert_eq!(wb.model.get_formatted_cell_value(sheet,4,2).unwrap(),if converted {"2024-01-15 12:00"} else {"2020-01-14 12:00"});
            assert_eq!(wb.model.get_formatted_cell_value(sheet,4,3).unwrap(),"12:00");
            assert_eq!(wb.model.get_formatted_cell_value(sheet,4,4).unwrap(),"36:00");
        }
    }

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

    #[test]
    fn xls_and_et_1904_conversion_preserves_clock_times_and_roundtrips() {
        let source=xls_fixture();assert_eq!(date_mode(&source),0);let source_stream=workbook_stream(&source);
        let xls1904=with_1904_date_mode(&source);assert_eq!(date_mode(&xls1904),1);let epoch_stream=workbook_stream(&xls1904);
        assert_eq!(source_stream.len(),epoch_stream.len());assert_eq!(source_stream.iter().zip(&epoch_stream).filter(|(a,b)|a!=b).count(),1);
        let original=xls1904.clone();let plain=Workbook::open(&source,FileKind::Xls,"plain 1900 XLS").unwrap();assert!(!plain.date1904_converted);assert!(!plain.compatibility_report(FileKind::Xls).has("sheet.date1904"));assert_legacy_values(&plain,false);
        for kind in [FileKind::Xls,FileKind::Et] {
            let converted=Workbook::open(&xls1904,kind,"1904 BIFF").unwrap();assert_legacy_values(&converted,true);assert!(converted.date1904_converted);assert!(converted.compatibility_report(FileKind::Xls).has("sheet.date1904"));assert_eq!(xls1904,original);
            let saved_xls=converted.save(FileKind::Xls).unwrap();assert_eq!(date_mode(&saved_xls),0);let reopened_xls=Workbook::open(&saved_xls,FileKind::Xls,"saved 1900 XLS").unwrap();assert!(!reopened_xls.date1904_converted);assert_legacy_values(&reopened_xls,true);
            let saved_xlsx=converted.save(FileKind::Xlsx).unwrap();let pkg=pureoffice_opc::Package::read(&saved_xlsx).unwrap();assert!(!crate::date_system::validate(&pkg).unwrap());let reopened_xlsx=Workbook::open(&saved_xlsx,FileKind::Xlsx,"saved 1900 XLSX").unwrap();assert!(!reopened_xlsx.date1904_converted);assert_legacy_values(&reopened_xlsx,true);
        }
    }

    #[test]
    fn external_xlwt_1904_xls_imports_effective_formats_and_roundtrips() {
        let bytes=include_bytes!("../tests/fixtures/independent-xlwt-1904.xls");let original=bytes.to_vec();assert_eq!(pureoffice_opc::sniff(bytes,"xls"),FileKind::Xls);assert_eq!(date_mode(bytes),1);
        let control=with_date_mode(bytes,1,0);assert_eq!(date_mode(&control),0);let plain=Workbook::open(&control,FileKind::Xls,"independent xlwt 1900 control").unwrap();assert!(!plain.date1904_converted);assert!(!plain.compatibility_report(FileKind::Xls).has("sheet.date1904"));assert_external_xlwt_values(&plain,false);
        let converted=Workbook::open(bytes,FileKind::Xls,"independent xlwt 1904").unwrap();assert!(converted.date1904_converted);assert!(converted.compatibility_report(FileKind::Xls).has("sheet.date1904"));assert_external_xlwt_values(&converted,true);assert_eq!(bytes.as_slice(),original.as_slice());
        let saved_xls=converted.save(FileKind::Xls).unwrap();assert_eq!(date_mode(&saved_xls),0);let reopened_xls=Workbook::open(&saved_xls,FileKind::Xls,"external saved XLS").unwrap();assert!(!reopened_xls.date1904_converted);assert_external_xlwt_values(&reopened_xls,true);
        let saved_xlsx=converted.save(FileKind::Xlsx).unwrap();let reopened_xlsx=Workbook::open(&saved_xlsx,FileKind::Xlsx,"external saved XLSX").unwrap();assert!(!reopened_xlsx.date1904_converted);assert_external_xlwt_values(&reopened_xlsx,true);
    }
}
