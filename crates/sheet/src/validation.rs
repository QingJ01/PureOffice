use crate::{Workbook,calc};
use calc::expressions::{lexer::{Lexer,LexerMode},parser::{new_parser_english,Node},token::TokenType,types::CellReferenceRC};

pub(crate) fn string_literal(value:&str)->bool {
    let mut lexer=Lexer::new(value,LexerMode::A1,calc::locale::get_default_locale(),calc::language::get_default_language());
    matches!(lexer.next_token(),TokenType::String(_))&&lexer.next_token()==TokenType::EOF
}

impl Workbook {
    pub(crate) fn strict_formula(&self,formula:&str,sheet:u32)->Result<(),String> {
        let body=formula.trim();let body=body.strip_prefix('=').unwrap_or(body);
        if body.is_empty() {return Err("Formula cannot be empty".into());}
        let locale=calc::locale::get_locale("en")?;let language=calc::language::get_language("en")?;
        let mut lexer=Lexer::new(body,LexerMode::A1,locale,language);let mut stack=Vec::new();
        loop {
            match lexer.next_token() {
                TokenType::EOF=>break,
                TokenType::Illegal(_)=>return Err("Invalid formula syntax".into()),
                TokenType::LeftParenthesis=>stack.push(TokenType::RightParenthesis),
                TokenType::LeftBrace=>stack.push(TokenType::RightBrace),
                TokenType::LeftBracket=>stack.push(TokenType::RightBracket),
                token @ (TokenType::RightParenthesis|TokenType::RightBrace|TokenType::RightBracket)=>if stack.pop()!=Some(token) {return Err("Unbalanced formula delimiters".into());},
                _=>{},
            }
        }
        if !stack.is_empty() {return Err("Unbalanced formula delimiters".into());}
        let sheets=self.sheet_names();let context=CellReferenceRC {sheet:sheets.get(sheet as usize).ok_or("Invalid worksheet")?.clone(),row:1,column:1};
        let mut parser=new_parser_english(sheets,self.defined_names(),self.model.get_model().workbook.tables.clone());
        // The closing delimiter forces the prefix parser to consume the entire expression.
        if matches!(parser.parse(&format!("({body})"),&context),Node::ParseErrorKind {..}) {return Err("Invalid formula or trailing input".into());}
        Ok(())
    }

    fn cf_value(&self,value:&str,sheet:u32)->Result<String,String> {
        let value=value.trim();
        if value.is_empty() {return Err("Conditional-format value cannot be empty".into());}
        if value.starts_with('"')&&!string_literal(value) {return Err("Invalid text constant: quote the entire literal or use = for a formula".into());}
        if value.starts_with('=')||value.starts_with('"')||value.strip_suffix('%').unwrap_or(value).parse::<f64>().is_ok_and(|n|n.is_finite())||matches!(value.to_ascii_uppercase().as_str(),"TRUE"|"FALSE") {
            self.strict_formula(value,sheet)?;return Ok(value.to_string());
        }
        if value.chars().any(|c|"(){}[]\"=<>+*/^&!:%\\".contains(c)) {return Err("Invalid value syntax: use = for a formula or double quotes for literal text".into());}
        Ok(format!("\"{value}\""))
    }

    pub(crate) fn validate_cf_input(&self,mut rule:calc::cf_types::CfRuleInput,sheet:u32)->Result<calc::cf_types::CfRuleInput,String> {
        use calc::cf_types::{CfRuleInput,ValueOperator};
        match &mut rule {
            CfRuleInput::CellIs {operator,formula,formula2,..}=>{
                *formula=self.cf_value(formula,sheet)?;
                if matches!(operator,ValueOperator::Between|ValueOperator::NotBetween)&&formula2.is_none() {return Err("A second conditional-format value is required".into());}
                if let Some(value)=formula2 {*value=self.cf_value(value,sheet)?;}
            },
            CfRuleInput::Formula {formula,..}=>self.strict_formula(formula,sheet)?,
            _=>{},
        }
        Ok(rule)
    }
}

pub(crate) fn cf_display_value(value:String)->String {
    let text=value.trim();
    if text.starts_with('=')||string_literal(text)||text.strip_suffix('%').unwrap_or(text).parse::<f64>().is_ok_and(|n|n.is_finite())||matches!(text.to_ascii_uppercase().as_str(),"TRUE"|"FALSE") {value} else {format!("={value}")}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fill_style,history::WorkbookHistory};
    use calc::cf_types::{CfRuleInput,ValueOperator};

    fn cell(value:&str,second:Option<&str>)->CfRuleInput {CfRuleInput::CellIs {operator:if second.is_some() {ValueOperator::Between} else {ValueOperator::Equal},formula:value.into(),formula2:second.map(str::to_string),format:fill_style(Some("#00FF00"),None),stop_if_true:true}}

    #[test]
    fn strict_cf_rejection_is_atomic_and_does_not_record_history() {
        let mut w=Workbook::new("validation");w.cf_add(cell("30",None)).unwrap();let mut h=WorkbookHistory::new(&w);let before=w.model.to_bytes();
        for bad in ["30)","=30)","=30 40","=SUM(1,2))","=1+","\"unfinished","\"a\"+1","\"a\" \"b\"",""] {
            assert!(w.cf_add(cell(bad,None)).is_err(),"{bad}");
            let mut edit=w.cf_edit(0,0).unwrap();edit.formula=bad.into();assert!(w.cf_update(0,0,"A1",edit).is_err(),"{bad}");
            assert!(w.cf_add(cell("1",Some(bad))).is_err(),"second: {bad}");
            let mut edit=w.cf_edit(0,0).unwrap();edit.operator=Some(ValueOperator::Between);edit.formula2=Some(bad.into());assert!(w.cf_update(0,0,"A1",edit).is_err());
            assert_eq!(w.model.to_bytes(),before);assert!(!h.record(&w));assert!(!h.can_undo());
        }
        for bad in ["30)","1 2","SUM(1,2))","1+","","=1=","1;2"] {
            let rule=CfRuleInput::Formula {formula:bad.into(),format:Default::default(),stop_if_true:false};assert!(w.cf_add(rule).is_err(),"{bad}");
            let mut edit=w.cf_edit(0,0).unwrap();edit.operator=None;edit.formula=bad.into();assert!(w.cf_update(0,0,"A1",edit).is_err(),"{bad}");
            assert_eq!(w.model.to_bytes(),before);assert!(!h.record(&w));
        }
    }

    #[test]
    fn cf_constants_and_explicit_formulas_roundtrip_without_prefix_loss() {
        let mut w=Workbook::new("values");
        for (input,expected) in [("30","30"),("North West","\"North West\""),("\"30)\"","\"30)\""),("\"a\"\"b\"","\"a\"\"b\""),("=SUM(1,2)","=SUM(1,2)"),("=$B$1","=$B$1"),("=\"a\"&A1","=\"a\"&A1"),("-3.5","-3.5")] {
            w.cf_add(cell(input,None)).unwrap();let index=w.cf_list(0).first().unwrap().index;let edit=w.cf_edit(0,index).unwrap();assert_eq!(edit.formula,expected);
            let range=edit.range.clone();w.cf_update(0,index,&range,edit).unwrap();assert_eq!(w.cf_edit(0,index).unwrap().formula,expected);
            let view=w.cf_list(0).into_iter().find(|r|r.index==index).unwrap();let calc::cf_types::CfRule::CellIs {formula,..}=view.cf_rule else {panic!("expected CellIs")};assert_eq!(formula,expected);
        }
        for valid in ["SUM(1,2)>0","$C2=\"Y\"","IF(A1=1,TRUE,FALSE)","\"a)b\"=\"a)b\"","SUM({1,2;3,4})>0"] {assert!(w.strict_formula(valid,0).is_ok(),"{valid}");}
        let expected=w.cf_list(0).iter().map(|r|w.cf_edit(0,r.index).unwrap().formula).collect::<Vec<_>>();
        for kind in [pureoffice_opc::FileKind::Xlsx,pureoffice_opc::FileKind::Xls] {
            let back=Workbook::open(&w.save(kind).unwrap(),kind,"roundtrip").unwrap();
            assert_eq!(back.cf_list(0).iter().map(|r|back.cf_edit(0,r.index).unwrap().formula).collect::<Vec<_>>(),expected);
        }
    }

    #[test]
    fn strict_names_reject_trailing_input_without_history_or_rename() {
        let mut w=Workbook::new("names");w.set_defined_name(None,"Good",None,"Sheet1!$B$1").unwrap();let mut h=WorkbookHistory::new(&w);let before=w.model.to_bytes();
        for bad in ["Sheet1!$B$1)","Sheet1!$B$1 junk","Sheet1!$B$1;A2","(Sheet1!$B$1","LAMBDA(x,x+1) junk","LAMBDA(x,x+1))",""] {
            assert!(w.set_defined_name(None,"New",None,bad).is_err(),"{bad}");
            assert!(w.set_defined_name(Some(("Good",None)),"Renamed",None,bad).is_err(),"{bad}");
            assert_eq!(w.model.to_bytes(),before);assert!(!h.record(&w));assert!(!h.can_undo());
        }
    }
}
