//! A1 formula text → BIFF8 parsed formula (`rgce`), for 另存为 .xls.
//! Covers what spreadsheets mostly hold: numbers, strings, booleans, cell
//! and area references (relative / $absolute, other sheets through
//! EXTERNSHEET), the arithmetic, comparison, concatenation and percent
//! operators, BIFF8 built-in functions in [`FUNCS`], and the WEEKNUM add-in.
//! Anything else
//! (functions newer than Excel 2003) returns
//! None and the cell is written as its value, as before.

use std::collections::HashMap;

#[derive(Default)]
pub struct NameIndex(HashMap<String,Vec<(Option<usize>,u32)>>);

impl NameIndex {
    pub fn new(entries:impl IntoIterator<Item=(String,Option<usize>)>) -> Self {
        let mut index=Self::default();
        for (i,(name,scope)) in entries.into_iter().enumerate() {index.0.entry(name.to_uppercase()).or_default().push((scope,i as u32+1));}
        index
    }
}

/// (name, BIFF function index, fixed argument count; None = variable).
const FUNCS: &[(&str, u16, Option<u8>)] = &[
    ("COUNT", 0, None), ("IF", 1, None), ("ISNA", 2, Some(1)), ("ISERROR", 3, Some(1)), ("SUM", 4, None), ("AVERAGE", 5, None),
    ("MIN", 6, None), ("MAX", 7, None), ("ROW", 8, None), ("COLUMN", 9, None), ("NA", 10, Some(0)), ("NPV", 11, None),
    ("STDEV", 12, None), ("DOLLAR", 13, None), ("FIXED", 14, None), ("SIN", 15, Some(1)), ("COS", 16, Some(1)), ("TAN", 17, Some(1)),
    ("ATAN", 18, Some(1)), ("PI", 19, Some(0)), ("SQRT", 20, Some(1)), ("EXP", 21, Some(1)), ("LN", 22, Some(1)), ("LOG10", 23, Some(1)),
    ("ABS", 24, Some(1)), ("INT", 25, Some(1)), ("SIGN", 26, Some(1)), ("ROUND", 27, Some(2)), ("LOOKUP", 28, None), ("INDEX", 29, None),
    ("REPT", 30, Some(2)), ("MID", 31, Some(3)), ("LEN", 32, Some(1)), ("VALUE", 33, Some(1)), ("TRUE", 34, Some(0)), ("FALSE", 35, Some(0)),
    ("AND", 36, None), ("OR", 37, None), ("NOT", 38, Some(1)), ("MOD", 39, Some(2)), ("VAR", 46, None), ("TEXT", 48, Some(2)),
    ("PV", 56, None), ("FV", 57, None), ("NPER", 58, None), ("PMT", 59, None), ("RATE", 60, None), ("MATCH", 64, None),
    ("DATE", 65, Some(3)), ("TIME", 66, Some(3)), ("DAY", 67, Some(1)), ("MONTH", 68, Some(1)), ("YEAR", 69, Some(1)), ("WEEKDAY", 70, None),
    ("HOUR", 71, Some(1)), ("MINUTE", 72, Some(1)), ("SECOND", 73, Some(1)), ("NOW", 74, Some(0)), ("ROWS", 76, Some(1)), ("COLUMNS", 77, Some(1)),
    ("SEARCH", 82, None), ("TRANSPOSE", 83, Some(1)), ("CHOOSE", 100, None), ("HLOOKUP", 101, None), ("VLOOKUP", 102, None), ("ISREF", 105, Some(1)),
    ("LOG", 109, None), ("CHAR", 111, Some(1)), ("LOWER", 112, Some(1)), ("UPPER", 113, Some(1)), ("PROPER", 114, Some(1)), ("LEFT", 115, None),
    ("RIGHT", 116, None), ("EXACT", 117, Some(2)), ("TRIM", 118, Some(1)), ("REPLACE", 119, Some(4)), ("SUBSTITUTE", 120, None), ("CODE", 121, Some(1)),
    ("FIND", 124, None), ("ISERR", 126, Some(1)), ("ISTEXT", 127, Some(1)), ("ISNUMBER", 128, Some(1)), ("ISBLANK", 129, Some(1)), ("T", 130, Some(1)),
    ("N", 131, Some(1)), ("DATEVALUE", 140, Some(1)), ("TIMEVALUE", 141, Some(1)), ("COUNTA", 169, None), ("PRODUCT", 183, None), ("FACT", 184, Some(1)),
    ("STDEVP", 193, None), ("VARP", 194, None), ("ISLOGICAL", 198, Some(1)), ("ROUNDUP", 212, Some(2)), ("ROUNDDOWN", 213, Some(2)), ("RANK", 216, None),
    ("TODAY", 221, Some(0)), ("MEDIAN", 227, None), ("SUMPRODUCT", 228, None), ("FLOOR", 285, Some(2)), ("CEILING", 288, Some(2)), ("SMALL", 324, Some(2)),
    ("LARGE", 325, Some(2)), ("CONCATENATE", 336, None), ("POWER", 337, Some(2)), ("SUMIF", 345, None), ("COUNTIF", 346, Some(2)), ("COUNTBLANK", 347, Some(1)),
    ("AVERAGEA", 361, None), ("MAXA", 362, None), ("MINA", 363, None),
];

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Bool(bool),
    /// (sheet, first (row, col, row_abs, col_abs), last for areas); 0-based.
    Ref(Option<String>, (u32, u32, bool, bool), Option<(u32, u32, bool, bool)>),
    Func(String),
    Name(Option<String>,String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
}

fn cell(s: &str) -> Option<((u32, u32, bool, bool), usize)> {
    let b = s.as_bytes();
    let mut i = 0;
    let col_abs = b.first() == Some(&b'$');
    if col_abs {
        i += 1;
    }
    let c0 = i;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == c0 || i - c0 > 3 {
        return None;
    }
    let col = s[c0..i].bytes().fold(0u32, |a, c| a * 26 + (c.to_ascii_uppercase() - b'A' + 1) as u32);
    let row_abs = b.get(i) == Some(&b'$');
    if row_abs {
        i += 1;
    }
    let r0 = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == r0 {
        return None;
    }
    let row: u32 = s[r0..i].parse().ok()?;
    if row == 0 || row > 65536 || col == 0 || col > 256 {
        return None;
    }
    Some(((row - 1, col - 1, row_abs, col_abs), i))
}

fn whole_axis(s:&str) -> Option<((u32,u32,bool,bool),(u32,u32,bool,bool),usize)> {
    fn part(s:&str,columns:bool) -> Option<(u32,bool,usize)> {
        let abs=s.starts_with('$');let start=usize::from(abs);
        let n=s.as_bytes()[start..].iter().take_while(|b|if columns {b.is_ascii_alphabetic()} else {b.is_ascii_digit()}).count();
        if n==0 || (columns&&n>3) {return None;}
        let value=if columns {s[start..start+n].bytes().fold(0,|v,c|v*26+u32::from(c.to_ascii_uppercase()-b'A'+1))} else {s[start..start+n].parse::<u32>().ok()?};
        let limit=if columns {256} else {65536};
        if value == 0 || value > limit { return None; }
        Some((value-1,abs,start+n))
    }
    let columns=s.trim_start_matches('$').as_bytes().first()?.is_ascii_alphabetic();
    let (a,aa,n)=part(s,columns)?;
    let rest=s[n..].trim_start();let rest=rest.strip_prefix(':')?.trim_start();
    let (b,ba,m)=part(rest,columns)?;let end=s.len()-rest.len()+m;
    if s[end..].starts_with(|c:char|!c.is_whitespace()&&!"+-*/^&=<>%,)".contains(c)) {return None;}
    Some(if columns {((0,a,true,aa),(65535,b,true,ba),end)} else {((a,0,aa,true),(b,255,ba,true),end)})
}

fn lex(src: &str) -> Option<Vec<Tok>> {
    let mut out = vec![];
    let s = src;
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next()?;
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        if c == '"' {
            let mut t = String::new();
            let mut j = i + 1;
            loop {
                let ch = s[j..].chars().next()?;
                j += ch.len_utf8();
                if ch == '"' {
                    if s[j..].starts_with('"') {
                        t.push('"');
                        j += 1;
                        continue;
                    }
                    break;
                }
                t.push(ch);
            }
            out.push(Tok::Str(t));
            i = j;
            continue;
        }
        if let Some((a,b,n))=whole_axis(rest) {
            out.push(Tok::Ref(None,a,Some(b)));i+=n;continue;
        }
        if c.is_ascii_digit() || (c == '.' && rest[1..].starts_with(|d: char| d.is_ascii_digit())) {
            let mut j = i;
            let bytes = s.as_bytes();
            while j < s.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
                j += 1;
            }
            if j < s.len() && (bytes[j] == b'E' || bytes[j] == b'e') {
                let mut k = j + 1;
                if k < s.len() && (bytes[k] == b'+' || bytes[k] == b'-') {
                    k += 1;
                }
                if k < s.len() && bytes[k].is_ascii_digit() {
                    j = k;
                    while j < s.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                }
            }
            out.push(Tok::Num(s[i..j].parse().ok()?));
            i = j;
            continue;
        }
        let two = rest.get(..2).unwrap_or("");
        if let Some(op) = ["<>", "<=", ">="].iter().find(|o| **o == two) {
            out.push(Tok::Op(op));
            i += 2;
            continue;
        }
        if let Some(op) = ["+", "-", "*", "/", "^", "&", "=", "<", ">", "%"].iter().find(|o| rest.starts_with(**o)) {
            out.push(Tok::Op(op));
            i += 1;
            continue;
        }
        match c {
            '(' => out.push(Tok::LParen),
            ')' => out.push(Tok::RParen),
            ',' => out.push(Tok::Comma),
            _ => {}
        }
        if matches!(c, '(' | ')' | ',') {
            i += 1;
            continue;
        }
        // A sheet prefix: 'Name'! or Name!.
        let mut sheet = None;
        let mut j = i;
        if c == '\'' {
            let mut t = String::new();
            let mut k = i + 1;
            loop {
                let ch = s[k..].chars().next()?;
                k += ch.len_utf8();
                if ch == '\'' {
                    if s[k..].starts_with('\'') {
                        t.push('\'');
                        k += 1;
                        continue;
                    }
                    break;
                }
                t.push(ch);
            }
            if !s[k..].starts_with('!') {
                return None;
            }
            sheet = Some(t);
            j = k + 1;
        } else {
            let end = rest.find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '.' || ch == '$')).map(|e| i + e).unwrap_or(s.len());
            if s[end..].starts_with('!') {
                sheet = Some(s[i..end].to_string());
                j = end + 1;
            }
        }
        if sheet.is_some()&&let Some((a,b,n))=whole_axis(&s[j..]) {
            out.push(Tok::Ref(sheet,a,Some(b)));i=j+n;continue;
        }
        if let Some((a, n)) = cell(&s[j..]) {
            let mut k = j + n;
            let mut b = None;
            if s[k..].starts_with(':') {
                let (x, m) = cell(&s[k + 1..])?;
                b = Some(x);
                k += 1 + m;
            }
            // `LOG10(`, `A1B` and the like are not references.
            if !s[k..].starts_with(|ch: char| ch.is_alphanumeric() || ch == '(' || ch == '_') {
                out.push(Tok::Ref(sheet, a, b));
                i = k;
                continue;
            }
        }
        let end = s[j..].find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '.' || ch == '\\')).map(|e| j + e).unwrap_or(s.len());
        if end == j {
            return None;
        }
        let word = s[j..end].to_uppercase();
        if sheet.is_none() && s[end..].trim_start().starts_with('(') {
            out.push(Tok::Func(word));
        } else if sheet.is_none() && (word == "TRUE" || word == "FALSE") {
            out.push(Tok::Bool(word == "TRUE"));
        } else {
            out.push(Tok::Name(sheet,word));
        }
        i = end;
    }
    Some(out)
}

struct P<'a> {
    toks: Vec<Tok>,
    at: usize,
    out: Vec<u8>,
    sheets: &'a [String],
    names: &'a NameIndex,
    scope: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.at).cloned();
        self.at += 1;
        t
    }

    fn binary(&mut self, level: usize) -> Option<()> {
        const LEVELS: [&[(&str, u8)]; 4] = [
            &[("=", 0x0B), ("<>", 0x0E), ("<", 0x09), ("<=", 0x0A), (">", 0x0D), (">=", 0x0C)],
            &[("&", 0x08)],
            &[("+", 0x03), ("-", 0x04)],
            &[("*", 0x05), ("/", 0x06)],
        ];
        if level == LEVELS.len() {
            return self.power();
        }
        self.binary(level + 1)?;
        while let Some(Tok::Op(op)) = self.peek() {
            let Some(&(_, ptg)) = LEVELS[level].iter().find(|(o, _)| o == op) else { break };
            self.at += 1;
            self.binary(level + 1)?;
            self.out.push(ptg);
        }
        Some(())
    }

    fn power(&mut self) -> Option<()> {
        self.postfix()?;
        while self.peek() == Some(&Tok::Op("^")) {
            self.at += 1;
            self.postfix()?;
            self.out.push(0x07);
        }
        Some(())
    }

    fn postfix(&mut self) -> Option<()> {
        self.unary()?;
        while self.peek() == Some(&Tok::Op("%")) {
            self.at += 1;
            self.out.push(0x14);
        }
        Some(())
    }

    fn unary(&mut self) -> Option<()> {
        match self.peek() {
            Some(Tok::Op("-")) => {
                self.at += 1;
                self.unary()?;
                self.out.push(0x13);
                Some(())
            }
            Some(Tok::Op("+")) => {
                self.at += 1;
                self.unary()?;
                self.out.push(0x12);
                Some(())
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Option<()> {
        match self.next()? {
            Tok::Num(n) => {
                if n.fract() == 0. && (0. ..=65535.).contains(&n) {
                    self.out.push(0x1E);
                    self.out.extend_from_slice(&(n as u16).to_le_bytes());
                } else {
                    self.out.push(0x1F);
                    self.out.extend_from_slice(&n.to_le_bytes());
                }
            }
            Tok::Str(s) => {
                let u: Vec<u16> = s.encode_utf16().collect();
                if u.len() > 255 {
                    return None;
                }
                self.out.extend_from_slice(&[0x17, u.len() as u8, 1]);
                u.iter().for_each(|c| self.out.extend_from_slice(&c.to_le_bytes()));
            }
            Tok::Bool(b) => self.out.extend_from_slice(&[0x1D, b as u8]),
            Tok::Name(sheet,name) => {
                let scope=match sheet {Some(ref s)=>self.sheets.iter().position(|n|n.eq_ignore_ascii_case(s))?,None=>self.scope};
                let candidates=self.names.0.get(&name)?;
                let local=candidates.iter().find(|(s,_)|*s==Some(scope));
                let global=if sheet.is_none() {candidates.iter().find(|(s,_)|s.is_none())} else {None};
                let index=local.or(global)?.1;
                self.out.push(0x43);self.out.extend_from_slice(&index.to_le_bytes());
            }
            Tok::Ref(sheet, a, b) => {
                let ixti = match &sheet {
                    Some(n) => Some(self.sheets.iter().position(|s| s.eq_ignore_ascii_case(n))? as u16),
                    None => None,
                };
                let col = |c: (u32, u32, bool, bool)| (c.1 as u16) | if c.3 { 0 } else { 0x4000 } | if c.2 { 0 } else { 0x8000 };
                let ptg = match (ixti.is_some(), b.is_some()) { (false, false) => 0x44, (false, true) => 0x25, (true, false) => 0x5A, (true, true) => 0x3B };
                self.out.push(ptg);
                if let Some(x) = ixti {
                    self.out.extend_from_slice(&x.to_le_bytes());
                }
                match b {
                    None => {
                        self.out.extend_from_slice(&(a.0 as u16).to_le_bytes());
                        self.out.extend_from_slice(&col(a).to_le_bytes());
                    }
                    Some(b) => {
                        let (r0,r1)=if a.0<=b.0 {(a,b)} else {(b,a)};
                        let (c0,c1)=if a.1<=b.1 {(a,b)} else {(b,a)};
                        self.out.extend_from_slice(&(r0.0 as u16).to_le_bytes());
                        self.out.extend_from_slice(&(r1.0 as u16).to_le_bytes());
                        self.out.extend_from_slice(&col((r0.0,c0.1,r0.2,c0.3)).to_le_bytes());
                        self.out.extend_from_slice(&col((r1.0,c1.1,r1.2,c1.3)).to_le_bytes());
                    }
                }
            }
            Tok::LParen => {
                self.binary(0)?;
                if self.next()? != Tok::RParen {
                    return None;
                }
                self.out.push(0x15);
            }
            Tok::Func(name) => {
                let weeknum=name.eq_ignore_ascii_case("WEEKNUM");
                let (ix,fixed)=if weeknum {(0x00FF,None)} else {let &(_,ix,fixed)=FUNCS.iter().find(|f| f.0 == name)?;(ix,fixed)};
                if self.next()? != Tok::LParen {
                    return None;
                }
                if weeknum {
                    let ixti=u16::try_from(self.sheets.len()).ok()?;
                    self.out.push(0x39);
                    self.out.extend_from_slice(&ixti.to_le_bytes());
                    self.out.extend_from_slice(&1u32.to_le_bytes());
                }
                let mut argc = 0u8;
                if self.peek() == Some(&Tok::RParen) {
                    self.at += 1;
                } else {
                    loop {
                        if matches!(self.peek(), Some(Tok::Comma) | Some(Tok::RParen)) {
                            self.out.push(0x16); // missing argument
                        } else {
                            self.binary(0)?;
                        }
                        argc = argc.checked_add(1)?;
                        match self.next()? {
                            Tok::Comma => continue,
                            Tok::RParen => break,
                            _ => return None,
                        }
                    }
                }
                if weeknum && !(1..=2).contains(&argc) {return None;}
                match fixed {
                    Some(n) if n == argc => {
                        self.out.push(0x41);
                        self.out.extend_from_slice(&ix.to_le_bytes());
                    }
                    Some(_) => return None,
                    None => {
                        if weeknum {argc=argc.checked_add(1)?;}
                        self.out.extend_from_slice(&[0x42, argc]);
                        self.out.extend_from_slice(&ix.to_le_bytes());
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }
}

/// The rgce of `formula` (with or without the leading `=`), with sheet
/// names resolved against `sheets` (their EXTERNSHEET indexes).
#[cfg(test)]
pub fn compile(formula: &str, sheets: &[String]) -> Option<Vec<u8>> {
    compile_with_names(formula,sheets,&NameIndex::default(),0)
}

pub fn compile_references(formula:&str,sheets:&[String],scope:usize) -> Option<Vec<u8>> {
    let mut toks=lex(formula.strip_prefix('=').unwrap_or(formula))?;
    if toks.first()==Some(&Tok::LParen)&&toks.last()==Some(&Tok::RParen) {toks.remove(0);toks.pop();}
    if toks.is_empty()||toks.len().is_multiple_of(2) {return None;}
    for (i,t) in toks.iter_mut().enumerate() {
        match t {
            Tok::Ref(sheet,_,_) if i.is_multiple_of(2)=>{if sheet.is_none() {*sheet=Some(sheets.get(scope)?.clone());}},
            Tok::Comma if i%2==1=>{},
            _=>return None,
        }
    }
    let empty=NameIndex::default();let mut p=P {toks,at:0,out:vec![],sheets,names:&empty,scope};p.binary(0)?;
    while p.peek()==Some(&Tok::Comma) {p.at+=1;p.binary(0)?;p.out.push(0x10);}
    (p.at==p.toks.len()&&p.out.len()<16384).then_some(p.out)
}

pub fn compile_with_names(formula:&str,sheets:&[String],names:&NameIndex,scope:usize) -> Option<Vec<u8>> {
    let src = formula.strip_prefix('=').unwrap_or(formula);
    let mut p = P { toks: lex(src)?, at: 0, out: vec![], sheets,names,scope };
    p.binary(0)?;
    (p.at == p.toks.len() && p.out.len() < 1800).then_some(p.out)
}

pub fn uses_weeknum(formula:&str) -> bool {
    lex(formula.strip_prefix('=').unwrap_or(formula)).is_some_and(|t|t.iter().any(|t|matches!(t,Tok::Func(n) if n.eq_ignore_ascii_case("WEEKNUM"))))
}

#[cfg(test)]
mod tests {
    use super::{compile,uses_weeknum};

    #[test]
    fn compiles_common_formulas() {
        let sheets = vec!["Sheet1".to_string(), "数据".to_string()];
        // A1+2 → RefV, Int, Add.
        assert_eq!(compile("=A1+2", &sheets).unwrap(), vec![0x44, 0, 0, 0, 0xC0, 0x1E, 2, 0, 0x03]);
        // $B$3 → absolute: no relative bits.
        assert_eq!(compile("=$B$3", &sheets).unwrap(), vec![0x44, 2, 0, 1, 0]);
        // SUM(A1:A3) → AreaR, FuncVar(1, 4).
        assert_eq!(compile("=SUM(A1:A3)", &sheets).unwrap(), vec![0x25, 0, 0, 2, 0, 0, 0xC0, 0, 0xC0, 0x42, 1, 4, 0]);
        // Precedence: 1+2*3 → 1 2 3 * +.
        assert_eq!(compile("=1+2*3", &sheets).unwrap(), vec![0x1E, 1, 0, 0x1E, 2, 0, 0x1E, 3, 0, 0x05, 0x03]);
        assert!(compile("=IF(A1>0,\"是\",\"否\")", &sheets).is_some());
        assert!(compile("='数据'!C2*10%", &sheets).unwrap().starts_with(&[0x5A, 1, 0]));
        assert!(compile("=ROUND(AVERAGE(B2:B9),2)", &sheets).is_some());
        // Unsupported: names, newer functions.
        assert!(compile("=Total*2", &sheets).is_none());
        assert!(compile("=SUM(A:A)", &sheets).is_some());
        assert!(compile("=IFERROR(A1,0)", &sheets).is_none());
        assert!(compile("=ROUND(1)", &sheets).is_none());
    }

    #[test]
    fn whole_axis_and_mixed_flags_match_biff8() {
        let sheets=vec!["数据 O'Brien".into()];
        assert_eq!(compile("A:A",&sheets).unwrap(),[0x25,0,0,255,255,0,0x40,0,0x40]);
        assert_eq!(compile("$B : $C",&sheets).unwrap(),[0x25,0,0,255,255,1,0,2,0]);
        assert_eq!(compile("$2:3",&sheets).unwrap(),[0x25,1,0,2,0,0,0,255,0x80]);
        assert_eq!(compile("$3:1",&sheets).unwrap(),[0x25,0,0,2,0,0,0x80,255,0]);
        assert_eq!(compile("A$3:$B1",&sheets).unwrap(),[0x25,0,0,2,0,0,0xC0,1,0]);
        assert_eq!(compile("$B1:A$3",&sheets).unwrap(),compile("A$3:$B1",&sheets).unwrap());
        assert!(compile("='数据 O''Brien'!IV:IV",&sheets).unwrap().starts_with(&[0x3B,0,0]));
        assert!(compile("=SUM('数据 O''Brien'!65536:65536)",&sheets).is_some());
        for bad in ["IW:IW","0:1","1:65537","A:1","1:B","A:A1","A:A_","1:2.5","A:A:C","$$A:B"] {assert!(compile(bad,&sheets).is_none(),"{bad}");}
    }

    #[test]
    fn invalid_zero_axis_endpoint_does_not_wrap_to_a_valid_range() {
        let sheets=vec!["Sheet1".into()];
        assert!(compile("0:1",&sheets).is_none());
        assert!(compile("A:0",&sheets).is_none());
    }

    #[test]
    fn weeknum_uses_the_biff_udf_token_and_name_reference() {
        let sheets=vec!["Sheet1".into()];
        assert_eq!(compile("=WEEKNUM(1)",&sheets).unwrap(),[0x39,1,0,1,0,0,0,0x1E,1,0,0x42,2,0xFF,0]);
        assert_eq!(compile("=WEEKNUM(A1,14)",&sheets).unwrap(),[0x39,1,0,1,0,0,0,0x44,0,0,0,0xC0,0x1E,14,0,0x42,3,0xFF,0]);
        assert!(compile("=1+WEEKNUM(A1+2,14)",&sheets).is_some());
        assert!(compile("=WEEKNUM()",&sheets).is_none());
        assert!(compile("=WEEKNUM(1,2,3)",&sheets).is_none());
        assert!(uses_weeknum("=1+WEEKNUM(A1,14)"));
    }
}
