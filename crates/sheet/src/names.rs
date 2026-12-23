use crate::{Workbook,UserModel,LANG,calc,column_name};
use calc::expressions::{lexer::{Lexer,LexerMode},token::TokenType};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct NameRange {pub sheet:u32,pub first:(i32,i32),pub last:(i32,i32)}

fn quote(sheet:&str) -> String {format!("'{}'!",sheet.replace('\'',"''"))}

impl Workbook {
    pub fn defined_names(&self) -> Vec<(String,Option<u32>,String)> {self.model.get_model().workbook.get_defined_names_with_scope()}

    pub fn selection_reference(&self) -> String {
        let sheet=self.model.get_selected_sheet();let (r,c,x,y)=self.selection();
        format!("{}${}${}:${}${}",quote(&self.sheet_names()[sheet as usize]),column_name(c),r,column_name(y),x)
    }

    pub fn name_range(&self,formula:&str,context:u32) -> Result<NameRange,String> {
        let locale=calc::locale::get_locale("en")?;let language=calc::language::get_language("en")?;
        let formula=formula.trim();let mut lexer=Lexer::new(formula.strip_prefix('=').unwrap_or(formula),LexerMode::A1,locale,language);
        let token=lexer.next_token();if lexer.next_token()!=TokenType::EOF {return Err("Expected a single cell or rectangular range".into());}
        let (sheet,first,last)=match token {
            TokenType::Reference {sheet,row,column,..}=>(sheet,(row,column),(row,column)),
            TokenType::Range {sheet,left,right}=>(sheet,(left.row,left.column),(right.row,right.column)),
            _=>return Err("Expected a cell or range reference".into()),
        };
        let sheet=match sheet {Some(name)=>self.sheet_names().iter().position(|s|s.to_lowercase()==name.to_lowercase()).map(|i|i as u32).ok_or("Worksheet not found")?,None=>context};
        if sheet as usize>=self.sheet_names().len() {return Err("Worksheet not found".into());}
        Ok(NameRange {sheet,first:(first.0.min(last.0),first.1.min(last.1)),last:(first.0.max(last.0),first.1.max(last.1))})
    }

    pub fn set_defined_name(&mut self,old:Option<(&str,Option<u32>)>,name:&str,scope:Option<u32>,formula:&str) -> Result<(),String> {
        if !crate::xls_names::valid(name) {return Err("Invalid name: use letters, digits, _ or .; no cell references; maximum 255 UTF-16 units".into());}
        let mut check=UserModel::from_bytes(&self.model.to_bytes(),LANG)?;
        if let Some((name,scope))=old {check.delete_defined_name(name,scope)?;}
        let formula=formula.trim().strip_prefix('=').unwrap_or(formula.trim());
        if formula.is_empty() {return Err("Refers to cannot be empty".into());}
        self.strict_formula(formula,scope.unwrap_or(self.model.get_selected_sheet()))?;
        let locale=calc::locale::get_locale("en")?;let language=calc::language::get_language("en")?;
        let mut lexer=Lexer::new(formula,LexerMode::A1,locale,language);
        let formula=if matches!(lexer.next_token(),TokenType::Reference {sheet:None,..}|TokenType::Range {sheet:None,..}) {
            let sheet=self.model.get_selected_sheet();let sheets=self.sheet_names();
            format!("{}{formula}",quote(sheets.get(sheet as usize).ok_or("Invalid scope")?))
        } else {formula.to_string()};
        check.is_valid_defined_name(name,scope,&formula)?;
        if let Some((old,old_scope))=old {self.model.update_defined_name(old,old_scope,name,scope,&formula)?;} else {self.model.new_defined_name(name,scope,&formula)?;}
        self.auto_evaluate();Ok(())
    }

    pub fn remove_defined_name(&mut self,name:&str,scope:Option<u32>) -> Result<(),String> {
        self.model.delete_defined_name(name,scope)?;self.auto_evaluate();Ok(())
    }

    pub fn name_box(&mut self,input:&str) -> Result<(NameRange,bool),String> {
        let input=input.trim();let current=self.model.get_selected_sheet();
        if let Ok(range)=self.name_range(input,current) {return Ok((range,false));}
        let names=self.defined_names();let equal=|n:&&(String,Option<u32>,String)|n.0.to_uppercase()==input.to_uppercase();
        let found=names.iter().filter(equal).find(|n|n.1==Some(current)).or_else(||names.iter().filter(equal).find(|n|n.1.is_none()));
        if let Some((_,scope,formula))=found {return Ok((self.name_range(formula,scope.unwrap_or(0))?,false));}
        self.set_defined_name(None,input,None,&self.selection_reference())?;
        Ok((self.name_range(&self.selection_reference(),current)?,true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::WorkbookHistory;
    use pureoffice_opc::FileKind;

    #[test]
    fn names_history_recalculation_and_recovery() {
        let mut w=Workbook::new("names");w.model.set_user_input(0,1,1,"4").unwrap();w.model.set_user_input(0,2,1,"9").unwrap();
        let mut h=WorkbookHistory::new(&w);w.set_defined_name(None,"Value",None,"=Sheet1!$A$1").unwrap();assert!(h.record(&w));
        h.undo(&mut w).unwrap();assert!(w.model.get_defined_name_list().is_empty());h.redo(&mut w).unwrap();assert_eq!(w.model.get_defined_name_list().len(),1);
        w.model.set_user_input(0,1,2,"=Value+1").unwrap();w.model.evaluate();h.record(&w);
        w.set_defined_name(Some(("Value",None)),"Amount",None,"=Sheet1!$A$2").unwrap();h.record(&w);
        assert_eq!(w.model.get_formatted_cell_value(0,1,2).unwrap(),"10");assert_eq!(w.model.get_cell_content(0,1,2).unwrap(),"=Amount+1");
        h.undo(&mut w).unwrap();assert_eq!(w.model.get_formatted_cell_value(0,1,2).unwrap(),"5");h.redo(&mut w).unwrap();assert_eq!(w.model.get_formatted_cell_value(0,1,2).unwrap(),"10");
        w.remove_defined_name("Amount",None).unwrap();h.record(&w);assert_ne!(w.model.get_formatted_cell_value(0,1,2).unwrap(),"10");h.undo(&mut w).unwrap();assert_eq!(w.model.get_formatted_cell_value(0,1,2).unwrap(),"10");
        h.redo(&mut w).unwrap();assert_ne!(w.model.get_formatted_cell_value(0,1,2).unwrap(),"10");h.undo(&mut w).unwrap();
        let back=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"recovery").unwrap();assert_eq!(back.model.get_defined_name_list(),w.model.get_defined_name_list());assert_eq!(back.model.get_formatted_cell_value(0,1,2).unwrap(),"10");
    }

    #[test]
    fn names_leave_results_alone_in_manual_mode() {
        let mut w=Workbook::new("names");for (r,c,v) in [(1,1,"1"),(1,2,"=A1*10")] {w.model.set_user_input(0,r,c,v).unwrap();}
        w.model.evaluate();w.set_calc_mode(crate::calcmode::CalcMode::Manual);w.model.set_user_input(0,1,1,"5").unwrap();
        let shown=|w:&Workbook,c:i32|w.model.get_formatted_cell_value(0,1,c).unwrap();
        w.set_defined_name(None,"Rate",None,"=Sheet1!$A$1").unwrap();w.model.set_user_input(0,1,3,"=Rate+1").unwrap();w.auto_evaluate();
        assert_eq!((shown(&w,2),shown(&w,3)),("10".into(),"6".into()));
        w.set_defined_name(Some(("Rate",None)),"Factor",None,"=Sheet1!$A$1").unwrap();assert_eq!(shown(&w,2),"10");
        w.remove_defined_name("Factor",None).unwrap();assert_eq!(shown(&w,2),"10");
        w.recalc().unwrap();assert_eq!(shown(&w,2),"50");
    }

    #[test]
    fn name_box_scope_case_creation_and_addresses() {
        let mut w=Workbook::new("names");w.model.new_sheet().unwrap();w.model.rename_sheet(1,"Data '中").unwrap();
        w.set_defined_name(None,"Area",None,"='Data ''中'!$B$2:$D$4").unwrap();w.set_defined_name(None,"Area",Some(0),"=Sheet1!$A$1").unwrap();
        w.model.set_selected_sheet(0).unwrap();
        w.set_defined_name(None,"Jump",None,"='Data ''中'!$D$4").unwrap();assert_eq!(w.name_box("jUmP").unwrap().0.sheet,1);
        assert_eq!(w.name_box("aReA").unwrap(),(NameRange {sheet:0,first:(1,1),last:(1,1)},false));
        w.model.set_selected_sheet(1).unwrap();assert_eq!(w.name_box("AREA").unwrap().0,NameRange {sheet:1,first:(2,2),last:(4,4)});
        w.set_defined_name(None,"OnActive",Some(0),"A3").unwrap();assert_eq!(w.name_range(&w.defined_names().into_iter().find(|n|n.0=="OnActive").unwrap().2,0).unwrap().sheet,1);
        assert_eq!(w.name_box("Sheet1!C5:A2").unwrap().0,NameRange {sheet:0,first:(2,1),last:(5,3)});
        w.select((3,2),(5,4));assert!(w.name_box("NewArea").unwrap().1);assert_eq!(w.name_box("newarea").unwrap().0.first,(3,2));
        for input in ["", "bad name", "bad!name", "=1+2", "==A1"] {let before=w.model.to_bytes();assert!(w.name_box(input).is_err());assert_eq!(before,w.model.to_bytes());}
    }

    #[test]
    fn names_validation_is_atomic_and_scoped() {
        let mut w=Workbook::new("names");w.set_defined_name(None,"Good",None,"=A1").unwrap();
        for bad in ["A1","R1C1","RC","1bad","bad name",&"n".repeat(256)] {assert!(w.set_defined_name(None,bad,None,"A1").is_err());}
        for (name,scope,formula) in [("good",None,"A2"),("Good",Some(99),"A1"),("Other",None,"A1+1"),("Other",None,""),("Other",None,"Missing!A1")] {let before=w.model.to_bytes();assert!(w.set_defined_name(None,name,scope,formula).is_err());assert_eq!(before,w.model.to_bytes());}
        w.set_defined_name(None,"Good",Some(0),"A2").unwrap();assert!(w.set_defined_name(Some(("Good",Some(0))),"Good",None,"A1").is_err());
        w.set_defined_name(Some(("Good",Some(0))),"Local",Some(0),"A3").unwrap();assert!(w.remove_defined_name("Missing",None).is_err());
    }

    #[test]
    fn names_keep_full_metadata_and_reject_non_rectangular_navigation() {
        let mut w=Workbook::new("names");let mut wb=w.model.get_model().workbook.clone();
        let formula="Sheet1!$A:$B,Sheet1!$1:$2";
        wb.defined_names.push(calc::types::DefinedName {name:"_xlnm.Print_Titles".into(),sheet_id:Some(wb.worksheets[0].sheet_id),formula:formula.into()});
        w.model=UserModel::from_model(calc::Model::from_workbook(wb,LANG).unwrap());
        assert_eq!(w.defined_names()[0].2,formula);let before=w.model.to_bytes();assert!(w.name_box("_xlnm.Print_Titles").is_err());assert_eq!(before,w.model.to_bytes());
        assert!(w.name_box("'Missing'!A1").is_err());assert!(w.name_range("A1+1",0).is_err());
        let mut h=WorkbookHistory::new(&w);w.remove_defined_name("_xlnm.Print_Titles",Some(0)).unwrap();h.record(&w);h.undo(&mut w).unwrap();assert_eq!(w.defined_names()[0].2,formula);
        let back=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"recovery").unwrap();assert_eq!(back.defined_names()[0].2,formula);
    }
}
