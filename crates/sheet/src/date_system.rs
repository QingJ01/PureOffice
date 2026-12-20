use crate::Error;
use pureoffice_opc::{Package, xml};
use quick_xml::{Reader, Writer, events::{BytesStart, Event}};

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
pub(crate) fn clear_flag(pkg:&mut Package)->Result<(),Error> {
    let main=pkg.main_part().ok_or(Error::InvalidDateSystem)?;
    let source=pkg.text(&main).ok_or(Error::InvalidDateSystem)?;
    let root=xml::parse(&source).ok_or(Error::InvalidDateSystem)?;
    if root.children.iter().filter(|node|node.name=="workbookPr").count()!=1 {return Err(Error::InvalidDateSystem);}
    let mut reader=Reader::from_str(&source);let mut depth=0usize;
    loop {
        let start=reader.buffer_position() as usize;
        let event=reader.read_event().map_err(|_|Error::InvalidDateSystem)?;
        let end=reader.buffer_position() as usize;
        match event {
            Event::Start(tag) if depth==1&&tag.local_name().as_ref()==b"workbookPr"=>{
                let rewritten=clear_start_tag(&tag,false)?;
                let mut fixed=String::with_capacity(source.len()+rewritten.len().saturating_sub(end-start));fixed.push_str(&source[..start]);fixed.push_str(std::str::from_utf8(&rewritten).map_err(|_|Error::InvalidDateSystem)?);fixed.push_str(&source[end..]);pkg.put(&main,fixed,None);return Ok(());
            }
            Event::Start(_) => depth+=1,
            Event::Empty(tag) if depth==1&&tag.local_name().as_ref()==b"workbookPr"=>{
                let rewritten=clear_start_tag(&tag,true)?;
                let mut fixed=String::with_capacity(source.len()+rewritten.len().saturating_sub(end-start));fixed.push_str(&source[..start]);fixed.push_str(std::str::from_utf8(&rewritten).map_err(|_|Error::InvalidDateSystem)?);fixed.push_str(&source[end..]);pkg.put(&main,fixed,None);return Ok(());
            }
            Event::End(_) => depth=depth.checked_sub(1).ok_or(Error::InvalidDateSystem)?,
            Event::Eof => return Err(Error::InvalidDateSystem),
            _=>(),
        }
    }
}

fn clear_start_tag(tag:&BytesStart<'_>,empty:bool)->Result<Vec<u8>,Error> {
    let name=std::str::from_utf8(tag.name().as_ref()).map_err(|_|Error::InvalidDateSystem)?.to_owned();
    let mut rewritten=BytesStart::new(name);let mut found=false;
    for attribute in tag.attributes().with_checks(true) {
        let attribute=attribute.map_err(|_|Error::InvalidDateSystem)?;
        let key=std::str::from_utf8(attribute.key.as_ref()).map_err(|_|Error::InvalidDateSystem)?;
        let value=attribute.unescape_value().map_err(|_|Error::InvalidDateSystem)?;
        let value=if key=="date1904" {
            if found||!matches!(value.as_ref(),"1"|"true") {return Err(Error::InvalidDateSystem);}
            found=true;"0"
        } else {value.as_ref()};
        rewritten.push_attribute((key,value));
    }
    if !found {return Err(Error::InvalidDateSystem);}
    let mut writer=Writer::new(Vec::new());
    writer.write_event(if empty {Event::Empty(rewritten)} else {Event::Start(rewritten)}).map_err(|_|Error::InvalidDateSystem)?;
    Ok(writer.into_inner())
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
    // Literal bounds of date validation are serials too; the sheets are
    // rewritten since the workbook now saves in the 1900 system.
    for (name,rules) in &mut wb.validations {
        let mut moved=false;
        for rule in rules.iter_mut().filter(|rule|rule.kind==crate::DvKind::Date) {
            for slot in [&mut rule.formula1,&mut rule.formula2] {
                if let Some(n)=slot.as_deref().and_then(|f|f.trim().parse::<f64>().ok()) {*slot=Some(format!("{}",n+EPOCH_GAP));moved=true;}
            }
        }
        if moved {wb.validation_dirty.insert(name.clone());}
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

    fn conversion_fixture(workbook_pr:&str)->Vec<u8> {
        let mut wb=Workbook::new("1904");
        for (row,value) in [(1,"0"),(2,"1"),(3,"1462"),(4,"43844")] {wb.model.set_user_input(0,row,1,value).unwrap();}
        for (col,value) in [(2,"43844"),(3,"0.5"),(4,"0.5"),(5,"=A4+1"),(6,"=43844+1")] {wb.model.set_user_input(0,1,col,value).unwrap();}
        let mut area=wb.area();area.row=1;area.column=1;area.width=1;area.height=4;wb.model.update_range_style(&area,"num_fmt","yyyy-mm-dd").unwrap();
        area.row=1;area.column=3;area.width=1;area.height=1;wb.model.update_range_style(&area,"num_fmt","h:mm").unwrap();
        area.column=4;wb.model.update_range_style(&area,"num_fmt","[h]:mm").unwrap();
        area.column=5;area.width=2;wb.model.update_range_style(&area,"num_fmt","yyyy-mm-dd").unwrap();
        let mut pkg=Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let xml=crate::preserve::set_child(&pkg.text(&main).unwrap(),"workbookPr",crate::preserve::BOOK_ORDER,Some(workbook_pr));
        let xml=crate::preserve::set_child(&xml,"extLst",crate::preserve::BOOK_ORDER,Some("<extLst xmlns:x=\"urn:future\"><ext uri=\"urn:future\"><x:future/></ext></extLst>"));
        pkg.put(&main,xml,None);
        pkg.write()
    }

    fn assert_converted_values(wb:&Workbook) {
        for (row,value) in [(1,1462.),(2,1463.),(3,2924.),(4,45306.)] {assert_eq!(number(wb,row,1),value,"A{row}");}
        assert_eq!(number(wb,1,2),43844.);
        assert_eq!(number(wb,1,3),0.5);
        assert_eq!(number(wb,1,4),0.5);
        assert_eq!(number(wb,1,5),45307.);
        assert_eq!(number(wb,1,6),43845.);
        assert_eq!(wb.model.get_cell_content(0,1,5).unwrap(),"=A4+1");
        assert_eq!(wb.model.get_cell_content(0,1,6).unwrap(),"=43844+1");
        for (row,value) in [(1,"1904-01-01"),(2,"1904-01-02"),(3,"1908-01-02"),(4,"2024-01-15")] {assert_eq!(wb.model.get_formatted_cell_value(0,row,1).unwrap(),value,"A{row}");}
        assert_eq!(wb.model.get_formatted_cell_value(0,1,3).unwrap(),"12:00");
        assert_eq!(wb.model.get_formatted_cell_value(0,1,4).unwrap(),"12:00");
        assert_eq!(wb.model.get_formatted_cell_value(0,1,5).unwrap(),"2024-01-16");
        assert_eq!(wb.model.get_formatted_cell_value(0,1,6).unwrap(),"2020-01-15");
    }

    #[test]
    fn converts_1904_workbooks_to_the_1900_system() {
        let bytes=conversion_fixture("<workbookPr date1904=\"1\" codeName=\"DateBook\" filterPrivacy=\"1\"/>");
        let original=bytes.clone();
        let opened=Workbook::open(&bytes,FileKind::Xlsx,"1904").unwrap();
        assert!(opened.date1904_converted);
        assert_converted_values(&opened);
        assert_eq!(bytes,original,"opening must not mutate the source package");
        let saved=opened.save(FileKind::Xlsx).unwrap();
        let pkg=Package::read(&saved).unwrap();
        assert!(!validate(&pkg).unwrap());
        let again=Workbook::open(&saved,FileKind::Xlsx,"1900 now").unwrap();
        assert!(!again.date1904_converted);
        assert_converted_values(&again);
        let saved_again=again.save(FileKind::Xlsx).unwrap();
        let twice=Workbook::open(&saved_again,FileKind::Xlsx,"1900 twice").unwrap();
        assert!(!twice.date1904_converted);
        assert_converted_values(&twice);
        assert!(opened.compatibility_report(FileKind::Xlsx).has("sheet.date1904"));
    }

    #[test]
    fn clears_1904_xml_lexical_forms_and_preserves_metadata() {
        for marker in [
            "<workbookPr date1904 = 'true' codeName = 'Book&amp;Name' filterPrivacy = '1'/>",
            "<workbookPr date1904 = \"&#49;\" codeName=\"DateBook\" filterPrivacy=\"1\"/>",
            "<x:workbookPr xmlns:x='http://schemas.openxmlformats.org/spreadsheetml/2006/main' date1904 = '&#x31;' codeName='DateBook' filterPrivacy='1'/>",
            "<x:workbookPr xmlns:x='http://schemas.openxmlformats.org/spreadsheetml/2006/main' date1904 = '&#x74;rue' codeName='DateBook' filterPrivacy='1'><x:future/></x:workbookPr>",
        ] {
            let bytes=conversion_fixture(marker);let original=bytes.clone();
            let opened=Workbook::open(&bytes,FileKind::Xlsx,"1904 XML spelling").unwrap();
            assert!(opened.date1904_converted,"{marker}");assert_converted_values(&opened);assert_eq!(bytes,original);
            let saved=opened.save(FileKind::Xlsx).unwrap();let pkg=Package::read(&saved).unwrap();assert!(!validate(&pkg).unwrap());
            let main=pkg.main_part().unwrap();let xml=pkg.text(&main).unwrap();let root=xml::parse(&xml).unwrap();let properties=root.child("workbookPr").unwrap();
            assert_eq!(properties.attr("date1904"),Some("0"));
            assert_eq!(properties.attr("codeName"),Some(if marker.contains("Book&amp;Name") {"Book&Name"} else {"DateBook"}));
            assert_eq!(properties.attr("filterPrivacy"),Some("1"));
            let extension=root.child("extLst").unwrap();
            assert!(extension.children.iter().any(|ext|ext.name=="ext"&&ext.children.iter().any(|child|child.name=="future")),"unknown workbook extension lost: {xml}");
            if marker.contains("xmlns:x") {assert!(properties.attrs.iter().any(|(name,value)|name=="xmlns:x"&&value=="http://schemas.openxmlformats.org/spreadsheetml/2006/main"));}
            if marker.contains("<x:future") {assert!(properties.children.iter().any(|child|child.name=="future"),"unknown workbookPr child lost: {xml}");}
            let reopened=Workbook::open(&saved,FileKind::Xlsx,"1900 after lexical conversion").unwrap();
            assert!(!reopened.date1904_converted);assert_converted_values(&reopened);
            let saved_twice=reopened.save(FileKind::Xlsx).unwrap();let twice=Workbook::open(&saved_twice,FileKind::Xlsx,"1900 after second save").unwrap();
            assert!(!twice.date1904_converted);assert_converted_values(&twice);
        }
    }

    #[test]
    fn clear_flag_rejects_a_missing_workbook_properties_node() {
        let mut pkg=Package::read(&fixture(Some("<workbookPr date1904=\"1\"/>"))).unwrap();
        let main=pkg.main_part().unwrap();let source=pkg.text(&main).unwrap();
        let source=crate::preserve::set_child(&source,"workbookPr",crate::preserve::BOOK_ORDER,None);
        pkg.put(&main,source,None);
        assert!(matches!(clear_flag(&mut pkg),Err(Error::InvalidDateSystem)));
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
