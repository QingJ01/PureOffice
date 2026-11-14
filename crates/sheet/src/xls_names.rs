//! BIFF8 NAME table and the name indexes shared by formula compilation.

use crate::{Workbook,xls_formula};
use std::collections::BTreeSet;

pub struct Name {
    pub name:String,
    pub scope:Option<usize>,
    pub rgce:Vec<u8>,
    pub builtin:Option<u8>,
}

#[derive(Default)]
pub struct Names {
    pub entries:Vec<Name>,
    pub lost:bool,
    pub invalid:bool,
}

pub(crate) fn valid(name:&str) -> bool {
    if name.encode_utf16().count()>255 {return false;}
    let mut chars=name.chars();
    if !chars.next().is_some_and(|c|c.is_alphabetic()||matches!(c,'_'|'\\')) || !chars.all(|c|c.is_alphanumeric()||matches!(c,'_'|'.')) {return false;}
    let upper=name.to_uppercase();
    if matches!(upper.as_str(),"R"|"C"|"TRUE"|"FALSE") {return false;}
    let mut col=0u32;let mut end=0;
    for (i,c) in upper.char_indices() {if !c.is_ascii_uppercase() {break;}col=col.saturating_mul(26).saturating_add(c as u32-'A' as u32+1);end=i+1;}
    if (1..=16384).contains(&col) && upper[end..].parse::<u32>().is_ok_and(|r|(1..=1048576).contains(&r)) {return false;}
    if let Some(rest)=upper.strip_prefix('R') && let Some((r,c))=rest.split_once('C') && (r.is_empty()||r.parse::<u32>().is_ok_and(|r|(1..=1048576).contains(&r))) && (c.is_empty()||c.parse::<u32>().is_ok_and(|c|(1..=16384).contains(&c))) {return false;}
    true
}

pub fn plan(w:&Workbook) -> Names {
    let sheets=w.sheet_names();let workbook=&w.model.get_model().workbook;
    let mut names=Names::default();let mut seen=BTreeSet::new();
    for n in &workbook.defined_names {
        let scope=n.sheet_id.and_then(|id|workbook.worksheets.iter().position(|s|s.sheet_id==id));
        if n.name.eq_ignore_ascii_case("_xlnm._FilterDatabase") && scope.is_some_and(|s|w.auto_filter(s as u32).is_some()) {continue;}
        if !valid(&n.name) || (n.sheet_id.is_some()&&scope.is_none()) || !seen.insert((scope,n.name.to_uppercase())) {names.invalid=true;names.lost=true;continue;}
        let builtin=match n.name.to_ascii_lowercase().as_str() {"_xlnm.print_area"=>Some(6),"_xlnm.print_titles"=>Some(7),_=>None};
        if (n.name.to_ascii_lowercase().starts_with("_xlnm.")&&builtin.is_none()) || n.name.eq_ignore_ascii_case("_FilterDatabase") || (builtin.is_some()&&scope.is_none()) {names.lost=true;continue;}
        let formula=n.formula.strip_prefix('=').unwrap_or(&n.formula);
        let Some(rgce)=xls_formula::compile_references(formula,&sheets,scope.unwrap_or(0)) else {names.lost=true;continue;};
        names.entries.push(Name {name:n.name.clone(),scope,rgce,builtin});
    }
    for (scope,sheet) in sheets.iter().enumerate() {
        if let Some(f)=w.auto_filter(scope as u32) && crate::xls_rules::valid_range(f.range) {
            let (r,c,x,y)=f.range;let formula=format!("'{}'!${}${}:${}${}",sheet.replace('\'',"''"),crate::column_name(c),r,crate::column_name(y),x);
            if let Some(rgce)=xls_formula::compile_references(&formula,&sheets,scope) {names.entries.push(Name {name:"_xlnm._FilterDatabase".into(),scope:Some(scope),rgce,builtin:Some(13)});}
        }
    }
    names
}

impl Names {
    pub fn indexes(&self) -> xls_formula::NameIndex {xls_formula::NameIndex::new(self.entries.iter().map(|n|(n.name.clone(),n.scope)))}

    pub fn records(&self) -> Vec<Vec<u8>> {
        self.entries.iter().map(|n| {
            let text:Vec<_>=n.name.encode_utf16().collect();let mut d=vec![0;14];
            d[3]=n.builtin.map(|_|1).unwrap_or(text.len() as u8);d[4..6].copy_from_slice(&(n.rgce.len() as u16).to_le_bytes());
            d[8..10].copy_from_slice(&n.scope.map(|s|s as u16+1).unwrap_or(0).to_le_bytes());
            if let Some(code)=n.builtin {d[0]=if code==13 {0x21} else {0x20};d.extend_from_slice(&[0,code]);} else {d.push(1);for ch in text {d.extend_from_slice(&ch.to_le_bytes());}}
            d.extend_from_slice(&n.rgce);d
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;
    use std::io::{Read,Write};

    fn records(bytes:&[u8]) -> Vec<(u16,Vec<u8>)> {
        let mut cfb=cfb::CompoundFile::open(std::io::Cursor::new(bytes)).unwrap();let mut stream=vec![];
        cfb.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();let mut out=vec![];let mut p=0;
        while p+4<=stream.len() {let id=u16::from_le_bytes([stream[p],stream[p+1]]);let n=u16::from_le_bytes([stream[p+2],stream[p+3]]) as usize;if p+4+n>stream.len() {break;}out.push((id,stream[p+4..p+4+n].to_vec()));p+=4+n;}
        out
    }

    fn definitions(w:&Workbook) -> Vec<(String,Option<usize>,String)> {
        let wb=&w.model.get_model().workbook;
        wb.defined_names.iter().map(|n|(n.name.clone(),n.sheet_id.map(|id|wb.worksheets.iter().position(|s|s.sheet_id==id).unwrap()),n.formula.clone())).collect()
    }

    fn install(w:&mut Workbook,entries:Vec<crate::calc::types::DefinedName>) {
        let mut wb=w.model.get_model().workbook.clone();wb.defined_names=entries;
        w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(wb,crate::LANG).unwrap());w.model.evaluate();
    }

    fn edit_stream(bytes:Vec<u8>,edit:impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut cfb=cfb::CompoundFile::open(std::io::Cursor::new(bytes)).unwrap();let mut stream=vec![];
        cfb.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();edit(&mut stream);
        {let mut file=cfb.open_stream("/Workbook").unwrap();file.set_len(stream.len() as u64).unwrap();file.write_all(&stream).unwrap();}
        cfb.flush().unwrap();cfb.into_inner().into_inner()
    }

    #[test]
    fn xls_scoped_names_tokens_roundtrip_and_live_calculation() {
        let mut w=Workbook::new("names");w.model.new_sheet().unwrap();w.model.new_sheet().unwrap();w.model.delete_sheet(1).unwrap();w.model.rename_sheet(1,"Data '中").unwrap();w.model.new_sheet().unwrap();w.model.rename_sheet(2,"Report").unwrap();
        for (s,r,v) in [(0,1,"4"),(0,2,"10"),(1,1,"7"),(1,2,"8")] {w.model.set_user_input(s,r,1,v).unwrap();}
        for (name,scope,formula) in [("Shared",None,"Sheet1!$A$1"),("Shared",Some(0),"Sheet1!$A$2"),("Shared",Some(1),"'Data ''中'!$A$1"),("Total",None,"'Data ''中'!$A$1:$A$2"),("_名称",None,"Sheet1!$A$1")] {w.model.new_defined_name(name,scope,formula).unwrap_or_else(|e|panic!("{name}: {e}"));}
        for (s,c,f) in [(0,3,"=Shared+1"),(1,3,"=Shared+1"),(0,4,"=SUM(Total)"),(0,5,"=Shared+_名称"),(0,6,"=\"Shared\"&_名称"),(2,3,"=Shared+2")] {w.model.set_user_input(s,1,c,f).unwrap();}
        w.model.evaluate();
        assert_eq!(w.model.get_formatted_cell_value(0,1,5).unwrap(),"14");
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.names"));assert!(!w.compatibility_report(FileKind::Xls).has("sheet.formulas"));
        let expected=definitions(&w);let formulas:Vec<_>=[(0,3),(1,3),(0,4),(0,5),(0,6),(2,3)].into_iter().map(|(s,c)|(s,c,w.model.get_cell_content(s,1,c).unwrap())).collect();
        assert_eq!(crate::xls_formula::compile_with_names("='Data ''中'!Shared",&w.sheet_names(),&plan(&w).indexes(),0).unwrap(),[0x43,3,0,0,0]);
        let raw=records(&w.save(FileKind::Xls).unwrap());let names:Vec<_>=raw.iter().filter(|(id,_)|*id==0x18).collect();assert_eq!(names.len(),5);
        assert!(raw.iter().position(|r|r.0==0x17).unwrap()<raw.iter().position(|r|r.0==0x18).unwrap());
        assert_eq!(names.iter().map(|(_,d)|u16::from_le_bytes([d[8],d[9]])).collect::<Vec<_>>(),[0,1,2,0,0]);
        assert_eq!(names[0].1[14],1);assert_eq!(names[0].1[15+"Shared".len()*2],0x5A);
        let tokens=&raw.iter().find(|(id,d)|*id==6&&d[2..4]==2u16.to_le_bytes()).unwrap().1[22..];assert_eq!(&tokens[..5],&[0x43,2,0,0,0]);
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {
            w=Workbook::open(&w.save(kind).unwrap(),kind,"names").unwrap();assert_eq!(definitions(&w),expected);
            for (s,c,f) in &formulas {assert_eq!(w.model.get_cell_content(*s,1,*c).unwrap(),*f);}
            assert_eq!(w.model.get_formatted_cell_value(0,1,3).unwrap(),"11");assert_eq!(w.model.get_formatted_cell_value(1,1,3).unwrap(),"8");assert_eq!(w.model.get_formatted_cell_value(0,1,4).unwrap(),"15");
            assert_eq!(w.model.get_formatted_cell_value(2,1,3).unwrap(),"6");assert_eq!(w.model.get_formatted_cell_value(0,1,6).unwrap(),"Shared4");
        }
        w.model.set_user_input(1,1,1,"20").unwrap();w.model.evaluate();assert_eq!(w.model.get_formatted_cell_value(0,1,4).unwrap(),"28");assert_eq!(w.model.get_formatted_cell_value(0,1,5).unwrap(),"14");assert_eq!(w.model.get_formatted_cell_value(1,1,3).unwrap(),"21");
        w.model.set_user_input(0,1,1,"11").unwrap();w.model.evaluate();assert_eq!(w.model.get_formatted_cell_value(2,1,3).unwrap(),"13");assert_eq!(w.model.get_formatted_cell_value(0,1,5).unwrap(),"21");
    }

    #[test]
    fn xls_many_names_use_full_one_based_indexes_and_references() {
        let mut w=Workbook::new("many names");w.model.set_user_input(0,1,1,"6").unwrap();
        install(&mut w,(0..1100).map(|i|crate::calc::types::DefinedName {name:format!("Value_{i}"),sheet_id:None,formula:"Sheet1!$A$1".into()}).collect());
        w.model.set_user_input(0,1,2,"=Value_1099+1").unwrap();w.model.evaluate();let expected=definitions(&w);
        let raw=records(&w.save(FileKind::Xls).unwrap());assert_eq!(raw.iter().filter(|r|r.0==0x18).count(),1100);
        let formula=&raw.iter().find(|r|r.0==6).unwrap().1;assert_eq!(&formula[22..27],&[0x43,0x4C,4,0,0]);
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"many names").unwrap();assert_eq!(definitions(&w),expected);assert_eq!(w.model.get_formatted_cell_value(0,1,2).unwrap(),"7");}
    }

    #[test]
    fn xls_invalid_and_unsupported_names_are_reported_not_silently_dropped() {
        for bad in ["", "A1", "XFD1048576", "R1C1", "RC", "R1C", "R", "C", "1name", "bad name", "bad!name", &"n".repeat(256)] {
            assert!(!valid(bad),"{bad}");let mut w=Workbook::new("invalid");install(&mut w,vec![crate::calc::types::DefinedName {name:bad.into(),formula:"Sheet1!$A$1".into(),sheet_id:None}]);
            assert!(w.compatibility_report(FileKind::Xls).has("sheet.names"));assert!(w.save(FileKind::Xls).is_err());
        }
        for good in ["_Name", "\\Name", "名称", "XFE1", &"n".repeat(255)] {assert!(valid(good),"{good}");}
        let mut w=Workbook::new("unsupported");install(&mut w,vec![crate::calc::types::DefinedName {name:"Future".into(),formula:"LAMBDA(x,x+1)".into(),sheet_id:None}]);
        w.model.set_user_input(0,1,1,"=Future(2)").unwrap();w.model.evaluate();let report=w.compatibility_report(FileKind::Xls);assert!(report.has("sheet.names"));assert!(report.has("sheet.formulas"));assert!(!report.blocked());
        assert!(!records(&w.save(FileKind::Xls).unwrap()).iter().any(|r|r.0==0x18));
        assert!(crate::xls_formula::compile_with_names("=Missing",&w.sheet_names(),&Default::default(),0).is_none());
        assert!(!Workbook::new("empty").compatibility_report(FileKind::Xls).has("sheet.names"));
        let mut mixed=Workbook::new("mixed names");install(&mut mixed,vec![crate::calc::types::DefinedName {name:"Future".into(),formula:"LAMBDA(x,x+1)".into(),sheet_id:None},crate::calc::types::DefinedName {name:"Keep".into(),formula:"Sheet1!$A$1".into(),sheet_id:None}]);
        mixed.model.set_user_input(0,1,1,"4").unwrap();mixed.model.set_user_input(0,1,2,"=Keep+1").unwrap();mixed.model.evaluate();
        let bytes=mixed.save(FileKind::Xls).unwrap();let raw=records(&bytes);assert_eq!(raw.iter().filter(|r|r.0==0x18).count(),1);assert_eq!(&raw.iter().find(|r|r.0==6).unwrap().1[22..27],&[0x43,1,0,0,0]);
        let back=Workbook::open(&bytes,FileKind::Xls,"mixed names").unwrap();assert_eq!(back.model.get_formatted_cell_value(0,1,2).unwrap(),"5");
        let mut boundary=Workbook::new("name boundary");let label="n".repeat(255);boundary.model.new_defined_name(&label,None,"Sheet1!$A$1").unwrap();let bytes=boundary.save(FileKind::Xls).unwrap();assert_eq!(records(&bytes).iter().find(|r|r.0==0x18).unwrap().1[3],255);
        assert_eq!(definitions(&Workbook::open(&bytes,FileKind::Xls,"name boundary").unwrap()),definitions(&boundary));
    }

    #[test]
    fn xls_print_area_titles_and_unsupported_filter_name() {
        let mut w=Workbook::new("print names");let id=w.model.get_model().workbook.worksheets[0].sheet_id;
        install(&mut w,vec![crate::calc::types::DefinedName {name:"_xlnm.Print_Area".into(),formula:"Sheet1!$A$1:$D$8".into(),sheet_id:Some(id)},crate::calc::types::DefinedName {name:"_xlnm.Print_Titles".into(),formula:"Sheet1!$A:$B,Sheet1!$1:$2".into(),sheet_id:Some(id)}]);
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.names"));let raw=records(&w.save(FileKind::Xls).unwrap());let labels:Vec<_>=raw.iter().filter(|r|r.0==0x18).map(|r|&r.1).collect();assert_eq!(labels.len(),2);assert_eq!(labels[0][0],0x20);assert_eq!(&labels[0][14..16],&[0,6]);assert_eq!(&labels[1][14..16],&[0,7]);assert_eq!(*labels[1].last().unwrap(),0x10);
        let expected=definitions(&w);
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"print names").unwrap();assert_eq!(definitions(&w),expected);}
        install(&mut w,vec![crate::calc::types::DefinedName {name:"_xlnm._FilterDatabase".into(),formula:"Sheet1!$A$1:$A$4".into(),sheet_id:Some(id)}]);assert!(w.compatibility_report(FileKind::Xls).has("sheet.names"));assert!(!w.compatibility_report(FileKind::Xls).blocked());
    }

    #[test]
    fn xls_hidden_scoped_name_optional_menu_tail_and_malformed_length() {
        let mut w=Workbook::new("name metadata");w.model.new_defined_name("Visible",Some(0),"Sheet1!$A$1").unwrap();
        let bytes=edit_stream(w.save(FileKind::Xls).unwrap(),|stream| {
            let mut p=0;
            while p+4<=stream.len() {
                let id=u16::from_le_bytes([stream[p],stream[p+1]]);let len=u16::from_le_bytes([stream[p+2],stream[p+3]]) as usize;
                if id==0x18 {stream[p+4]|=1;stream[p+14]=4;stream[p+2..p+4].copy_from_slice(&((len+5) as u16).to_le_bytes());stream.splice(p+4+len..p+4+len,[0,b'M',b'e',b'n',b'u']);break;}
                p+=4+len;
            }
            let mut p=0;
            while p+4<=stream.len() {
                let id=u16::from_le_bytes([stream[p],stream[p+1]]);let len=u16::from_le_bytes([stream[p+2],stream[p+3]]) as usize;
                if id==0x85 {let start=u32::from_le_bytes(stream[p+4..p+8].try_into().unwrap());stream[p+4..p+8].copy_from_slice(&(start+5).to_le_bytes());}
                if id==0xA {break;}p+=4+len;
            }
        });
        let book=calamine::open_workbook_auto_from_rs(std::io::Cursor::new(bytes.clone())).unwrap();let calamine::Sheets::Xls(book)=book else {panic!("XLS");};
        let info=&book.defined_names_with_scope()[0];assert_eq!(info.scope,Some(0));assert!(info.hidden);assert_eq!(info.formula,"Sheet1!$A$1");
        let back=Workbook::open(&bytes,FileKind::Xls,"hidden").unwrap();assert_eq!(definitions(&back),definitions(&w));
        let broken=edit_stream(bytes,|stream| {let mut p=0;while p+4<=stream.len() {let id=u16::from_le_bytes([stream[p],stream[p+1]]);let len=u16::from_le_bytes([stream[p+2],stream[p+3]]) as usize;if id==0x18 {stream[p+7]=255;break;}p+=4+len;}});
        assert!(Workbook::open(&broken,FileKind::Xls,"bad name length").is_err());
    }
}
