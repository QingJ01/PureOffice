use crate::Error;
use pureoffice_opc::{Package, xml};

/// Days between the 1900 and 1904 epochs (1904-01-01 is serial 1462 in the
/// 1900 system).
pub const EPOCH_GAP:f64=1462.;

/// `Ok(true)` for a well-formed 1904 workbook, `Ok(false)` for 1900.
pub(crate) fn validate(pkg:&Package)->Result<bool,Error> {
    let Some(main)=pkg.main_part() else {return Ok(false)};
    let Some(source)=pkg.text(&main) else {return Ok(false)};
    let Some(root)=xml::parse(&source) else {
        return if source.contains("date1904") {Err(Error::InvalidDateSystem)} else {Ok(false)};
    };
    let properties:Vec<_>=root.children.iter().filter(|node|node.name=="workbookPr").collect();
    if properties.len()>1 {return Err(Error::InvalidDateSystem);}
    let Some(properties)=properties.first() else {return Ok(false)};
    let mut date1904=None;
    for (name,value) in &properties.attrs {
        if name=="date1904" {
            if date1904.is_some() {return Err(Error::InvalidDateSystem);}
            date1904=Some(value.as_str());
        } else if name.rsplit(':').next()==Some("date1904") {
            return Err(Error::InvalidDateSystem);
        }
    }
    match date1904 {
        None|Some("0"|"false")=>Ok(false),
        Some("1"|"true")=>Ok(true),
        Some(_)=>Err(Error::InvalidDateSystem),
    }
}

/// The main part with `date1904` switched off, so the preserved package
/// saves as a 1900 workbook after the dates were moved.
pub(crate) fn clear_flag(pkg:&mut Package) {
    let Some(main)=pkg.main_part() else {return};
    let Some(xml)=pkg.text(&main) else {return};
    let Some(start)=xml.find("<workbookPr") else {return};
    let end=xml[start..].find('>').map(|e|start+e).unwrap_or(xml.len());
    let tag=&xml[start..end];
    let fixed=tag.replace("date1904=\"1\"","date1904=\"0\"").replace("date1904=\"true\"","date1904=\"0\"");
    if fixed!=tag {pkg.put(&main,format!("{}{}{}",&xml[..start],fixed,&xml[end..]),None);}
}

/// Whether a number format shows a calendar date (has a year or day part),
/// as opposed to a plain number, a time of day or a duration.
pub fn is_calendar_format(fmt:&str)->bool {
    let mut plain=String::new();let mut quoted=false;let mut bracket=false;let mut escape=false;
    for c in fmt.chars() {
        if escape {escape=false;continue;}
        match c {
            '\\'=>escape=true,
            '"'=>quoted = !quoted,
            '['  if !quoted=>bracket=true,
            ']' if !quoted=>bracket=false,
            _ if quoted||bracket=>{},
            _=>plain.push(c.to_ascii_lowercase()),
        }
    }
    // "general" is the one keyword that contains neither letter.
    plain!="general"&&(plain.contains('y')||plain.contains('d'))
}

/// Move every date-formatted numeric constant from the 1904 to the 1900
/// epoch. Formulas are left alone: they recalculate in the 1900 system.
pub(crate) fn shift_dates(wb:&mut crate::Workbook) {
    use ironcalc::base::cell::CellValue;
    for (si,_) in wb.sheet_names().iter().enumerate() {
        let sheet=si as u32;let (rows,cols)=wb.used(sheet);
        for r in 1..=rows {
            for c in 1..=cols {
                let Ok(content)=wb.model.get_cell_content(sheet,r,c) else {continue};
                if content.is_empty()||content.starts_with('=') {continue;}
                let Ok(CellValue::Number(n))=wb.model.get_model().get_cell_value_by_index(sheet,r,c) else {continue};
                let Ok(style)=wb.model.get_cell_style(sheet,r,c) else {continue};
                if !is_calendar_format(&style.num_fmt) {continue;}
                let _=wb.model.set_user_input(sheet,r,c,&format!("{}",n+EPOCH_GAP));
            }
        }
    }
    wb.model.evaluate();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Workbook, calc::cell::CellValue};
    use pureoffice_opc::{FileKind, Package};

    fn fixture(workbook_pr:Option<&str>)->Vec<u8> {
        let mut wb=Workbook::new("date system");
        for (row,col,value) in [(1,1,"Date"),(1,2,"Amount"),(2,1,"0"),(2,2,"10"),(3,1,"1"),(3,2,"20"),(4,1,"1462"),(4,2,"30")] {
            wb.model.set_user_input(0,row,col,value).unwrap();
        }
        let mut pkg=Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let xml=pkg.text(&main).unwrap().to_string();
        let xml=crate::preserve::set_child(&xml,"workbookPr",crate::preserve::BOOK_ORDER,workbook_pr);
        pkg.put(&main,xml,None);
        pkg.write()
    }

    fn number(wb:&Workbook,row:i32,col:i32)->f64 {
        match wb.model.get_model().get_cell_value_by_index(0,row,col).unwrap() {
            CellValue::Number(n)=>n,
            other=>panic!("expected numeric cell, got {other:?}"),
        }
    }

    #[test]
    fn converts_1904_workbooks_to_the_1900_system() {
        // 2024-01-15 is 43844 in the 1904 system and 45306 in the 1900 one.
        let mut wb=Workbook::new("1904");
        wb.model.set_user_input(0,1,1,"43844").unwrap();
        wb.model.set_user_input(0,1,2,"43844").unwrap();
        wb.model.set_user_input(0,1,3,"0.5").unwrap();
        wb.model.set_user_input(0,1,4,"=A1+1").unwrap();
        let mut a=wb.area();a.row=1;a.column=1;a.width=1;a.height=1;
        wb.model.update_range_style(&a,"num_fmt","yyyy-mm-dd").unwrap();
        a.column=3;wb.model.update_range_style(&a,"num_fmt","[h]:mm").unwrap();
        let mut pkg=Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let xml=crate::preserve::set_child(&pkg.text(&main).unwrap(),"workbookPr",crate::preserve::BOOK_ORDER,Some("<workbookPr date1904=\"1\"/>"));
        pkg.put(&main,xml,None);
        let bytes=pkg.write();
        let opened=Workbook::open(&bytes,FileKind::Xlsx,"1904").unwrap();
        assert!(opened.date1904_converted);
        assert_eq!(number(&opened,1,1),45306.,"the date moves to the 1900 epoch");
        assert_eq!(number(&opened,1,2),43844.,"a plain number stays");
        assert_eq!(number(&opened,1,3),0.5,"a duration stays");
        assert_eq!(opened.model.get_formatted_cell_value(0,1,1).unwrap(),"2024-01-15");
        let saved=opened.save(FileKind::Xlsx).unwrap();
        let pkg=Package::read(&saved).unwrap();
        assert!(!pkg.text(&pkg.main_part().unwrap()).unwrap().contains("date1904=\"1\""));
        let again=Workbook::open(&saved,FileKind::Xlsx,"1900 now").unwrap();
        assert!(!again.date1904_converted);
        assert_eq!(again.model.get_formatted_cell_value(0,1,1).unwrap(),"2024-01-15");
        assert!(opened.compatibility_report(FileKind::Xlsx).has("sheet.date1904"));
    }

    #[test]
    fn calendar_formats_are_told_from_times_and_numbers() {
        for f in ["yyyy-mm-dd","m/d/yy","d-mmm","[$-804]yyyy\"年\"m\"月\"d\"日\"","dddd"] {assert!(is_calendar_format(f),"{f}");}
        for f in ["general","0.00","h:mm","[h]:mm:ss","0.00E+00","\"day\" 0","@"] {assert!(!is_calendar_format(f),"{f}");}
    }

    #[test]
    fn rejects_malformed_or_duplicate_date1904_metadata() {
        for marker in [
            "<workbookPr date1904=\"yes\"/>",
            "<workbookPr date1904=\"TRUE\"/>",
            "<workbookPr date1904=\"0\" date1904=\"1\"/>",
            "<workbookPr date1904=\"0\"/><workbookPr date1904=\"1\"/>",
            "<workbookPr xmlns:x=\"urn:invalid\" x:date1904=\"0\"/>",
            "<workbookPr date1904=\"1\"",
        ] {
            let bytes=fixture(Some(marker));
            let error=match Workbook::open(&bytes,FileKind::Xlsx,"invalid date metadata") {
                Err(error)=>error,
                Ok(_)=>panic!("invalid marker was accepted: {marker}"),
            };
            assert!(matches!(&error,Error::InvalidDateSystem),"{marker}: {error}");
            let message=error.to_string();
            assert!(message.contains("invalid workbook date-system metadata")&&message.contains("工作簿日期系统元数据无效"));
        }
    }

    #[test]
    fn accepts_1900_date1904_forms_and_allows_edit_save() {
        for marker in [None,Some("<workbookPr date1904=\"false\"/>"),Some("<workbookPr date1904=\"0\"/>")] {
            let bytes=fixture(marker);
            let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"1900 workbook").unwrap();
            assert_eq!(number(&wb,2,1),0.);
            assert_eq!(number(&wb,4,1),1462.);
            wb.model.set_user_input(0,2,2,"11").unwrap();
            wb.model.evaluate();
            let saved=wb.save(FileKind::Xlsx).unwrap();
            if let Some(marker)=marker {
                let value=if marker.contains("false") {"false"} else {"0"};
                let pkg=Package::read(&saved).unwrap();
                let main=pkg.main_part().unwrap();
                assert!(pkg.text(&main).unwrap().contains(&format!("date1904=\"{value}\"")));
            }
            let reopened=Workbook::open(&saved,FileKind::Xlsx,"edited 1900 workbook").unwrap();
            assert_eq!(number(&reopened,2,1),0.);
            assert_eq!(number(&reopened,2,2),11.);
            assert_eq!(number(&reopened,4,1),1462.);
        }
    }
}
