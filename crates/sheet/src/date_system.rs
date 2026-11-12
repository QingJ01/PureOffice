use crate::Error;
use pureoffice_opc::{Package, xml};

pub(crate) fn validate(pkg:&Package)->Result<(),Error> {
    let Some(main)=pkg.main_part() else {return Ok(())};
    let Some(source)=pkg.text(&main) else {return Ok(())};
    let Some(root)=xml::parse(&source) else {
        return if source.contains("date1904") {Err(Error::InvalidDateSystem)} else {Ok(())};
    };
    let properties:Vec<_>=root.children.iter().filter(|node|node.name=="workbookPr").collect();
    if properties.len()>1 {return Err(Error::InvalidDateSystem);}
    let Some(properties)=properties.first() else {return Ok(())};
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
        None|Some("0"|"false")=>Ok(()),
        Some("1"|"true")=>Err(Error::UnsupportedDateSystem),
        Some(_)=>Err(Error::InvalidDateSystem),
    }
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
    fn rejects_1904_epochs_before_import_for_xlsx_family() {
        for value in ["1","true"] {
            let marker=format!("<workbookPr date1904=\"{value}\"/>");
            let bytes=fixture(Some(&marker));
            let original=bytes.clone();
            for kind in [FileKind::Xlsx,FileKind::Xlsm,FileKind::Xltx] {
                let error=match Workbook::open(&bytes,kind,"1904 workbook") {
                    Err(error)=>error,
                    Ok(_)=>panic!("1904 workbook was accepted as {kind:?}"),
                };
                assert!(matches!(&error,Error::UnsupportedDateSystem));
                let message=error.to_string();
                assert!(message.contains("unsupported workbook date system")&&message.contains("不支持 1904"));
                assert_eq!(bytes,original);
            }
        }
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
