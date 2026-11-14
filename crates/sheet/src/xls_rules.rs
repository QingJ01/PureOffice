use crate::{Workbook,Error,AutoFilter,FilterCol,Cmp,calc::{cf_types::{CfRule,CfRuleInput,ValueOperator},types::{Color,Dxf,DxfFont,Fill,Border,BorderItem,BorderStyle}}};
use std::collections::BTreeSet;

type Rect=(i32,i32,i32,i32);
type Record=(u16,Vec<u8>);
fn u16_at(d:&[u8],i:usize) -> u16 {u16::from_le_bytes([d[i],d[i+1]])}
fn u32_at(d:&[u8],i:usize) -> u32 {u32::from_le_bytes(d[i..i+4].try_into().unwrap())}
fn put16(d:&mut [u8],i:usize,n:u16) {d[i..i+2].copy_from_slice(&n.to_le_bytes());}
fn put32(d:&mut [u8],i:usize,n:u32) {d[i..i+4].copy_from_slice(&n.to_le_bytes());}
pub fn valid_range((r,c,x,y):Rect) -> bool {r>=1&&c>=1&&x>=r&&y>=c&&x<=65536&&y<=256}
fn range_text((r,c,x,y):Rect) -> String {let a=format!("{}{r}",crate::column_name(c));if (r,c)==(x,y) {a} else {format!("{a}:{}{x}",crate::column_name(y))}}
fn ref8(d:&mut Vec<u8>,(r,c,x,y):Rect) {for n in [r-1,x-1,c-1,y-1] {d.extend_from_slice(&(n as u16).to_le_bytes());}}
fn read_ref8(d:&[u8]) -> Option<Rect> {if d.len()<8 {return None;}let v=(i32::from(u16_at(d,0))+1,i32::from(u16_at(d,4))+1,i32::from(u16_at(d,2))+1,i32::from(u16_at(d,6))+1);valid_range(v).then_some(v)}
fn bounds(v:&[Rect]) -> Option<Rect> {v.iter().copied().reduce(|(r,c,x,y),(a,b,z,t)|(r.min(a),c.min(b),x.max(z),y.max(t)))}
fn literal(s:&str) -> String {s.replace('~',"~~").replace('*',"~*").replace('?',"~?")}
fn unliteral(s:&str) -> Option<String> {let mut out=String::new();let mut chars=s.chars();while let Some(c)=chars.next() {match c {'~'=>out.push(chars.next()?), '*'|'?'=>return None,_=>out.push(c)}}Some(out)}
fn op_code(op:Cmp) -> u8 {match op {Cmp::Lt=>1,Cmp::Eq=>2,Cmp::Le=>3,Cmp::Gt=>4,Cmp::Ne=>5,Cmp::Ge=>6}}
fn read_op(op:u8) -> Option<Cmp> {Some(match op {1=>Cmp::Lt,2=>Cmp::Eq,3=>Cmp::Le,4=>Cmp::Gt,5=>Cmp::Ne,6=>Cmp::Ge,_=>return None})}

fn operand(value:&str,op:Cmp,value_set:bool) -> Option<([u8;10],Vec<u8>)> {
    let mut d=[0;10];d[1]=op_code(op);
    if value.is_empty() && matches!(op,Cmp::Eq|Cmp::Ne) {d[0]=if op==Cmp::Eq {12} else {14};d[1]=0;return Some((d,vec![]));}
    if let Ok(n)=value.parse::<f64>() {
        if n.is_finite()&&(!value_set||n.to_string()==value) {d[0]=4;d[2..10].copy_from_slice(&n.to_le_bytes());return Some((d,vec![]));}
        if !value_set {return None;}
    }
    let chars:Vec<_>=literal(value).encode_utf16().collect();if chars.len()>255 {return None;}
    d[0]=6;d[6]=chars.len() as u8;let mut text=vec![1];for c in chars {text.extend_from_slice(&c.to_le_bytes());}Some((d,text))
}

fn filter_column(f:&FilterCol) -> Option<Vec<u8>> {
    let col=f.col();if col>255 {return None;}let mut d=vec![0;24];put16(&mut d,0,col as u16);
    let criteria=match f {
        FilterCol::Values {values,..} if !values.is_empty()&&values.len()<=2=>{
            let mut values:Vec<_>=values.iter().collect();values.sort();let mut flags=0;
            for i in 0..values.len() {flags|=2<<i;}put16(&mut d,2,flags);
            values.into_iter().map(|v|(v.as_str(),Cmp::Eq)).collect::<Vec<_>>()
        },
        FilterCol::Custom {op,val,..}=>vec![(val.as_str(),*op)],
        FilterCol::Top10 {val,top,percent,..} if val.is_finite()&&val.fract()==0.&&(1. ..=500.).contains(val)&&(!percent||*val<=100.)=>{
            put16(&mut d,2,0x10|if *top {0x20} else {0}|if *percent {0x40} else {0}|((*val as u16)<<7));return Some(d);
        },
        _=>return None,
    };
    for (i,(v,op)) in criteria.into_iter().enumerate() {let (cond,text)=operand(v,op,matches!(f,FilterCol::Values {..}))?;d[4+i*10..14+i*10].copy_from_slice(&cond);d.extend_from_slice(&text);}
    Some(d)
}

pub fn filter_records(w:&Workbook,sheet:u32) -> (Vec<Record>,bool) {
    let Some(f)=w.auto_filter(sheet) else {return (vec![],false);};if !valid_range(f.range) {return (vec![],true);}
    let mut cols=vec![];let mut lost=false;let mut seen=BTreeSet::new();
    for c in &f.cols {
        if c.col() as i64>i64::from(f.range.3-f.range.1)||!seen.insert(c.col()) {lost=true;continue;}
        if let Some(d)=filter_column(c) {cols.push((0x009E,d));} else {lost=true;}
    }
    let mut records=vec![];if !cols.is_empty() {records.push((0x009B,vec![]));}
    records.push((0x009D,((f.range.3-f.range.1+1) as u16).to_le_bytes().to_vec()));records.extend(cols);(records,lost)
}

pub fn filters_lost(w:&Workbook) -> bool {w.filters.keys().any(|k|!w.sheet_names().contains(k))||(0..w.sheet_names().len()).any(|s|filter_records(w,s as u32).1)}

fn read_operand(d:&[u8],p:&mut usize,i:usize) -> Option<(Cmp,String)> {
    let a=d.get(i..i+10)?;let op=if a[0]==12 {Cmp::Eq} else if a[0]==14 {Cmp::Ne} else {read_op(a[1])?};
    let value=match a[0] {
        4=>{let n=f64::from_le_bytes(a[2..10].try_into().ok()?);if !n.is_finite() {return None;}n.to_string()},
        2=>{let bits=u32_at(a,2);let n=if bits&2!=0 {f64::from((bits as i32)>>2)} else {f64::from_bits(u64::from(bits&!3)<<32)};let n=if bits&1!=0 {n/100.} else {n};if !n.is_finite() {return None;}n.to_string()},
        6=>{let flags=*d.get(*p)?;*p+=1;if flags>1 {return None;}let n=usize::from(a[6]);let width=usize::from(flags)+1;let raw=d.get(*p..*p+n*width)?;*p+=n*width;
            let value=if flags==1 {String::from_utf16(&raw.as_chunks::<2>().0.iter().map(|c|u16::from_le_bytes(*c)).collect::<Vec<_>>()).ok()?} else {raw.iter().map(|c|char::from(*c)).collect()};unliteral(&value)?},
        12|14=>String::new(),
        _=>return None,
    };Some((op,value))
}

fn read_filter(d:&[u8],width:i32) -> Option<FilterCol> {
    if d.len()<24 {return None;}let col=u32::from(u16_at(d,0));if i64::from(col)>=i64::from(width) {return None;}let flags=u16_at(d,2);
    if flags&0x10!=0 {let val=f64::from(flags>>7);if !(1. ..=500.).contains(&val) {return None;}return Some(FilterCol::Top10 {col,val,top:flags&0x20!=0,percent:flags&0x40!=0});}
    let mut p=24;let mut criteria=vec![];for i in 0..2 {if d[4+i*10]!=0 {criteria.push((i,read_operand(d,&mut p,4+i*10)?));}}
    if p!=d.len()||criteria.is_empty() {return None;}
    if criteria.iter().all(|(i,(op,_))|*op==Cmp::Eq&&flags&(2<<i)!=0) && (criteria.len()==1||flags&1==0) {
        return Some(FilterCol::Values {col,values:criteria.into_iter().map(|(_,(_,v))|v).collect()});
    }
    if criteria.len()==1 {let (_, (op,val))=criteria.remove(0);return Some(FilterCol::Custom {col,op,val});}
    if flags&1==0&&criteria.iter().all(|(_, (op,_))|*op==Cmp::Eq) {return Some(FilterCol::Values {col,values:criteria.into_iter().map(|(_,(_,v))|v).collect()});}
    None
}

pub struct Rule {kind:u8,op:u8,a:Vec<u8>,b:Vec<u8>,dxf:Dxf}
pub struct Group {ranges:Vec<Rect>,rules:Vec<Rule>}
pub struct CfLoss {pub zh:String,pub en:String}
pub struct CfPlan {pub groups:Vec<Group>,pub losses:Vec<CfLoss>}

// CF uses signed relative offsets (RefN/AreaN), unlike ordinary cell formulas.
fn cf_tokens(bytes:&[u8],origin:(u16,u16),encode:bool) -> Option<Vec<u8>> {
    let mut d=bytes.to_vec();let mut p=0;
    while p<d.len() {
        let raw=d[p];let t=if raw>=0x20 {(raw&0x1F)|0x20} else {raw};
        let len=match t {0x03..=0x16=>1,0x17=>{let n=usize::from(*d.get(p+1)?);let flags=*d.get(p+2)?;if flags>1 {return None;}3+n*(usize::from(flags)+1)},0x1C|0x1D=>2,0x1E|0x21=>3,0x1F=>9,0x22=>4,0x23=>5,0x24|0x2C=>5,0x25|0x2D=>9,0x19=>{let f=*d.get(p+1)?;let n=usize::from(u16_at(d.get(p..p+4)?,2));if f&4!=0 {4+2*(n+1)} else {4}},_=>return None};
        d.get(p..p+len)?;
        let reference=if encode {matches!(t,0x24|0x25)} else {matches!(t,0x2C|0x2D)};
        if reference {
            let area=matches!(t,0x25|0x2D);let n=if area {2} else {1};
            for i in 0..n {
                let row_at=p+1+i*2;let col_at=p+1+n*2+i*2;let row=u16_at(&d,row_at);let col=u16_at(&d,col_at);
                let row=if col&0x8000!=0 {if encode {row.wrapping_sub(origin.0)} else {row.wrapping_add(origin.0)}} else {row};
                let c=col as u8;let c=if col&0x4000!=0 {if encode {c.wrapping_sub(origin.1 as u8)} else {c.wrapping_add(origin.1 as u8)}} else {c};
                put16(&mut d,row_at,row);put16(&mut d,col_at,(col&0xC000)|u16::from(c));
            }
            d[p]=if encode {raw+8} else {raw-8};
        }
        p+=len;
    }Some(d)
}

fn value_op(op:&ValueOperator) -> u8 {match op {ValueOperator::Between=>1,ValueOperator::NotBetween=>2,ValueOperator::Equal=>3,ValueOperator::NotEqual=>4,ValueOperator::GreaterThan=>5,ValueOperator::LessThan=>6,ValueOperator::GreaterThanOrEqual=>7,ValueOperator::LessThanOrEqual=>8}}
fn from_value_op(op:u8) -> Option<ValueOperator> {Some(match op {1=>ValueOperator::Between,2=>ValueOperator::NotBetween,3=>ValueOperator::Equal,4=>ValueOperator::NotEqual,5=>ValueOperator::GreaterThan,6=>ValueOperator::LessThan,7=>ValueOperator::GreaterThanOrEqual,8=>ValueOperator::LessThanOrEqual,_=>return None})}

pub fn cf_plan(w:&Workbook,sheet:u32) -> CfPlan {
    let mut result=CfPlan {groups:vec![],losses:vec![]};let names=crate::xls_names::plan(w).indexes();let sheets=w.sheet_names();
    for cf in w.cf_list(sheet) {
        let losses=&mut result.losses;
        let mut warn=|zh:&str,en:&str|losses.push(CfLoss {zh:format!("工作表“{}”区域 {}（规则优先级 {}）：{zh}",sheets[sheet as usize],cf.range,cf.priority),en:format!("Sheet '{}' range {} (rule priority {}): {en}",sheets[sheet as usize],cf.range,cf.priority)});
        let (kind,op,a,b2,stop)=match &cf.cf_rule {
            CfRule::CellIs {operator,formula,formula2,stop_if_true,..}=>(1,value_op(operator),formula.as_str(),formula2.as_deref(),*stop_if_true),
            CfRule::Formula {formula,stop_if_true,..}=>(2,0,formula.as_str(),None,*stop_if_true),
            CfRule::DataBar {..}=>{warn("数据条规则需要 CF12，XLS 导出不写入该规则。","Data bars require CF12; this rule is omitted from XLS export.");continue;},
            CfRule::ColorScale {..}=>{warn("色阶规则需要 CF12，XLS 导出不写入该规则。","Color scales require CF12; this rule is omitted from XLS export.");continue;},
            CfRule::IconSet {..}|CfRule::IconRating {..}=>{warn("图标规则需要 CF12，XLS 导出不写入该规则。","Icons require CF12; this rule is omitted from XLS export.");continue;},
            _=>{warn("该规则类型未支持 BIFF8 编码，XLS 导出不写入该规则。","This rule type has no supported BIFF8 encoding and is omitted from XLS export.");continue;},
        };
        let ranges:Option<Vec<_>>=cf.range.split_whitespace().map(|s|crate::autofilter::ref_range(s).filter(|r|valid_range(*r))).collect();
        let Some(ranges)=ranges.filter(|r|!r.is_empty()&&r.len()<=1024) else {warn("应用区域超出 BIFF8 的 65536 行、256 列或 1024 个区域限制，XLS 导出不写入该规则。","The range exceeds BIFF8 limits of 65536 rows, 256 columns or 1024 areas; this rule is omitted from XLS export.");continue;};let b=bounds(&ranges).unwrap();
        let origin=((b.0-1) as u16,(b.1-1) as u16);
        let compile=|f:&str|crate::xls_formula::compile_with_names(f,&sheets,&names,sheet as usize).and_then(|t|cf_tokens(&t,origin,true));
        let Some(a)=compile(a) else {warn("公式无法编译为 BIFF8，XLS 导出不写入该规则。","The formula cannot be compiled to BIFF8; this rule is omitted from XLS export.");continue;};
        let b=if let Some(b)=b2 {let Some(b)=compile(b) else {warn("第二个值的公式无法编译为 BIFF8，XLS 导出不写入该规则。","The second value's formula cannot be compiled to BIFF8; this rule is omitted from XLS export.");continue;};b} else {vec![]};
        if kind==1 && ((op<=2)!=!b.is_empty()) {warn("比较条件的第二个值缺失或多余，XLS 导出不写入该规则。","The comparison has a missing or unexpected second value; this rule is omitted from XLS export.");continue;}
        let Some(mut dxf)=w.model.get_model().get_dxf_for_conditional_formatting(sheet,cf.index).ok().flatten() else {warn("差分样式无法读取，XLS 导出不写入该规则。","The differential style cannot be read; this rule is omitted from XLS export.");continue;};
        let size=12+a.len()+b.len()+if dxf.font.is_some() {118} else {0}+if dxf.border.is_some() {8} else {0}+if dxf.fill.is_some() {4} else {0};
        if size>8224 {warn("规则超过 BIFF8 的 8224 字节记录限制，XLS 导出不写入该规则。","The rule exceeds BIFF8's 8224-byte record limit and is omitted from XLS export.");continue;}
        let append=result.groups.last().is_some_and(|g|g.ranges==ranges&&g.rules.len()<3);
        if !append&&result.groups.len()>=32767 {warn("规则组数超过 BIFF8 的 32767 组限制，XLS 导出不写入该规则。","The number of rule groups exceeds BIFF8's 32767-group limit; this rule is omitted from XLS export.");continue;}
        if dxf.num_fmt.take().is_some() {warn("数字格式无法写入经典 CF，该差分属性将丢失。","Classic CF export does not support this differential number format; the property is lost.");}
        if dxf.alignment.take().is_some() {warn("对齐方式无法写入经典 CF，该差分属性将丢失。","Classic CF export does not support this differential alignment; the property is lost.");}
        if let Some(font)=&mut dxf.font && font.sz.is_some_and(|s|!(1..=409).contains(&s)) {font.sz=None;warn("差分字号超出 1–409 磅，XLS 导出将忽略该字号。","The differential font size is outside 1–409 points; XLS export ignores that size.");}
        if !stop {warn("经典 CF 隐含 stopIfTrue=true；该规则的“遇真停止”关闭状态无法保留。","Classic CF implies stopIfTrue=true; this rule's disabled Stop If True setting cannot be retained.");}
        if append {let g=result.groups.last_mut().unwrap();
            g.rules.push(Rule {kind,op,a,b,dxf});
        } else {
            result.groups.push(Group {ranges,rules:vec![Rule {kind,op,a,b,dxf}]});
        }
    }result
}

pub fn colors(w:&Workbook) -> Vec<Color> {
    let mut out=vec![];for s in 0..w.sheet_names().len() {for g in cf_plan(w,s as u32).groups {for r in g.rules {
        if let Some(f)=r.dxf.font {out.push(f.color);}
        if let Some(f)=r.dxf.fill {out.push(f.color);}
        if let Some(b)=r.dxf.border {for e in [b.left,b.right,b.top,b.bottom,b.diagonal].into_iter().flatten() {out.push(e.color);}}
    }}}out
}

pub fn cf_records(w:&Workbook,sheet:u32,color:impl Fn(&Color)->Option<u16>) -> Vec<Record> {
    let mut out=vec![];
    for (i,g) in cf_plan(w,sheet).groups.into_iter().enumerate() {
        let mut header=(g.rules.len() as u16).to_le_bytes().to_vec();header.extend_from_slice(&((i as u16*2)|1).to_le_bytes());ref8(&mut header,bounds(&g.ranges).unwrap());header.extend_from_slice(&(g.ranges.len() as u16).to_le_bytes());for r in g.ranges {ref8(&mut header,r);}out.push((0x01B0,header));
        for r in g.rules {
            let mut flags=0x003FFFFFu32;let mut fmt=vec![];
            if let Some(font)=r.dxf.font {
                flags|=0x04000000;let mut f=vec![0;118];put32(&mut f,64,font.sz.map(|s|s as u32*20).unwrap_or(u32::MAX));
                put32(&mut f,68,if font.i==Some(true) {2} else {0}|if font.strike==Some(true) {128} else {0});put16(&mut f,72,if font.b==Some(true) {700} else {400});
                put16(&mut f,76,u16::from(font.u==Some(true)));put32(&mut f,80,color(&font.color).map(u32::from).unwrap_or(u32::MAX));
                put32(&mut f,88,0x9A&!if font.i.is_some() {2} else {0}&!if font.strike.is_some() {128} else {0});
                put32(&mut f,92,1);put32(&mut f,96,u32::from(font.u.is_none()));put32(&mut f,100,u32::from(font.b.is_none()));put32(&mut f,104,1);put32(&mut f,112,0x7FFFFFFF);put16(&mut f,116,1);fmt.extend(f);
            }
            if let Some(b)=r.dxf.border {
                flags|=0x10000000;flags&=!0xFC00;
                let code=|e:&Option<BorderItem>|e.as_ref().map(|e|u32::from(crate::xls::border_style_code(&e.style))).unwrap_or(0);
                let icv=|e:&Option<BorderItem>|e.as_ref().and_then(|e|color(&e.color)).map(u32::from).unwrap_or(64);
                let a=code(&b.left)|(code(&b.right)<<4)|(code(&b.top)<<8)|(code(&b.bottom)<<12)|(icv(&b.left)<<16)|(icv(&b.right)<<23)|(u32::from(b.diagonal_down)<<30)|(u32::from(b.diagonal_up)<<31);
                let c=icv(&b.top)|(icv(&b.bottom)<<7)|(icv(&b.diagonal)<<14)|(code(&b.diagonal)<<21);fmt.extend_from_slice(&a.to_le_bytes());fmt.extend_from_slice(&c.to_le_bytes());
            }
            if let Some(fill)=r.dxf.fill {flags|=0x20000000;flags&=!0x70000;let c=color(&fill.color);fmt.extend_from_slice(&(if c.is_some() {1u16<<10} else {0}).to_le_bytes());fmt.extend_from_slice(&(c.unwrap_or(64)|(64<<7)).to_le_bytes());}
            let mut d=vec![r.kind,r.op];d.extend_from_slice(&(r.a.len() as u16).to_le_bytes());d.extend_from_slice(&(r.b.len() as u16).to_le_bytes());d.extend_from_slice(&flags.to_le_bytes());d.extend_from_slice(&0x8002u16.to_le_bytes());d.extend(fmt);d.extend(r.a);d.extend(r.b);out.push((0x01B1,d));
        }
    }out
}

fn palette_color(palette:&[u32;56],n:u16) -> Color {match n {0..=7=>Color::Rgb(format!("#{:06X}",[0,0xFFFFFF,0xFF0000,0x00FF00,0x0000FF,0xFFFF00,0xFF00FF,0x00FFFF][n as usize])),8..=63=>Color::Rgb(format!("#{:06X}",palette[n as usize-8])),_=>Color::None}}
fn border_item(style:u32,color:u16,palette:&[u32;56]) -> Option<Option<BorderItem>> {Some(if style==0 {None} else {Some(BorderItem {style:match style {1=>BorderStyle::Thin,2=>BorderStyle::Medium,4=>BorderStyle::Dotted,5=>BorderStyle::Thick,6=>BorderStyle::Double,8=>BorderStyle::MediumDashed,10=>BorderStyle::MediumDashDot,12=>BorderStyle::MediumDashDotDot,13=>BorderStyle::SlantDashDot,_=>return None},color:palette_color(palette,color)})})}

fn read_cf(d:&[u8],palette:&[u32;56],origin:(u16,u16),decode:impl Fn(&[u8])->Option<String>) -> Option<CfRuleInput> {
    if d.len()<12 {return None;}let (kind,op)=(d[0],d[1]);let (na,nb)=(usize::from(u16_at(d,2)),usize::from(u16_at(d,4)));let flags=u32_at(d,6);let mut p=12;let mut format=Dxf::default();
    if flags&0x04000000!=0 {
        let f=d.get(p..p+118)?;p+=118;let options=u32_at(f,68);let modified=u32_at(f,88);let height=u32_at(f,64);
        format.font=Some(DxfFont {b:(u32_at(f,100)==0).then(||u16_at(f,72)>=700),i:(modified&2==0).then_some(options&2!=0),strike:(modified&128==0).then_some(options&128!=0),u:(u32_at(f,96)==0).then(||u16_at(f,76)!=0),sz:(height!=u32::MAX).then_some((height/20) as i32),color:palette_color(palette,u32_at(f,80) as u16)});
    }
    if flags&(0x08000000|0x40000000)!=0 {return None;}
    if flags&0x10000000!=0 {
        let f=d.get(p..p+8)?;p+=8;let a=u32_at(f,0);let b=u32_at(f,4);
        // The model replaces the complete border, so partial BIFF overrides cannot be represented exactly.
        if flags&0xFC00!=0 {return None;}
        format.border=Some(Border {left:border_item(a&15,((a>>16)&127) as u16,palette)?,right:border_item((a>>4)&15,((a>>23)&127) as u16,palette)?,top:border_item((a>>8)&15,(b&127) as u16,palette)?,bottom:border_item((a>>12)&15,((b>>7)&127) as u16,palette)?,diagonal:border_item((b>>21)&15,((b>>14)&127) as u16,palette)?,diagonal_down:a&0x40000000!=0,diagonal_up:a&0x80000000!=0});
    }
    if flags&0x20000000!=0 {let f=d.get(p..p+4)?;p+=4;if flags&0x70000!=0 {return None;}let pattern=u16_at(f,0)>>10;if pattern>1 {return None;}format.fill=Some(Fill {color:if pattern==0 {Color::None} else {palette_color(palette,u16_at(f,2)&127)}});}
    if p+na+nb!=d.len()||na==0 {return None;}
    let a=decode(&cf_tokens(d.get(p..p+na)?,origin,false)?)?;let b=if nb>0 {Some(decode(&cf_tokens(d.get(p+na..p+na+nb)?,origin,false)?)?)} else {None};
    Some(match kind {1=>{let operator=from_value_op(op)?;if (op<=2)!=b.is_some() {return None;}CfRuleInput::CellIs {operator,formula:a,formula2:b,format,stop_if_true:true}},2 if op==0&&b.is_none()=>CfRuleInput::Formula {formula:a,format,stop_if_true:true},_=>return None})
}

pub fn read<R:std::io::Read+std::io::Seek>(w:&mut Workbook,xls:&calamine::Xls<R>) -> Result<(bool,bool),Error> {
    let mut palette=crate::xls_styles::PALETTE;
    if let Some(d)=xls.palette_record() && d.len()>=2 {for (i,c) in d[2..].as_chunks::<4>().0.iter().take(usize::from(u16_at(d,0)).min(56)).enumerate() {palette[i]=(u32::from(c[0])<<16)|(u32::from(c[1])<<8)|u32::from(c[2]);}}
    let mut filters_lost=false;let mut conditional_lost=false;
    for (sheet,name) in w.sheet_names().into_iter().enumerate() {
        let recs=xls.worksheet_rule_records(&name).ok_or_else(||Error::Corrupt("Missing XLS worksheet rule table".into()))?;
        let mut filter=None;let mut filter_width=0;
        for (id,d) in recs {if *id==0x009D {if d.len()!=2 {filters_lost=true;continue;}filter_width=i32::from(u16_at(d,0));
            if let Some(n)=xls.defined_names_with_scope().iter().find(|n|n.scope==Some(sheet)&&n.name.eq_ignore_ascii_case("_xlnm._FilterDatabase")) && let Ok(r)=w.name_range(&n.formula,sheet as u32) {let range=(r.first.0,r.first.1,r.last.0,r.last.1);if r.sheet==sheet as u32&&valid_range(range)&&range.3-range.1+1==filter_width {filter=Some(AutoFilter {range,cols:vec![]});}}
            if filter.is_none() {filters_lost=true;}
        }}
        let mut cf_range=None;let mut remaining=0usize;let mut pending=vec![];
        for (id,d) in recs {
            match *id {
                0x009E=>{if let Some(f)=&mut filter {if let Some(col)=read_filter(d,filter_width) {if f.cols.iter().any(|c|c.col()==col.col()) {filters_lost=true;} else {f.cols.push(col);}} else {filters_lost=true;}} else {filters_lost=true;}},
                0x01B0=>{
                    if remaining!=0 {conditional_lost=true;}cf_range=None;remaining=0;
                    if d.len()<14 {conditional_lost=true;continue;}let n=usize::from(u16_at(d,12));let rules=usize::from(u16_at(d,0));
                    if n==0||n>1024||rules==0||rules>3||d.len()!=14+n*8 {conditional_lost=true;continue;}
                    let ranges:Option<Vec<_>>=d[14..].as_chunks::<8>().0.iter().map(|r|read_ref8(r)).collect();
                    if let Some(ranges)=ranges {let b=bounds(&ranges).unwrap();cf_range=Some((ranges.iter().map(|r|range_text(*r)).collect::<Vec<_>>().join(" "),((b.0-1) as u16,(b.1-1) as u16)));remaining=rules;} else {conditional_lost=true;}
                },
                0x01B1=>{
                    if remaining==0 {conditional_lost=true;continue;}remaining-=1;
                    if let Some((range,origin))=&cf_range {
                        let decode=|t:&[u8]|xls.decode_formula_tokens(&name,t).ok().map(|f|crate::legacy::swap_gt(&f));
                        if let Some(rule)=read_cf(d,&palette,*origin,decode) {pending.push((range.clone(),rule));} else {conditional_lost=true;}
                    }
                },
                0x0879..=0x087B=>conditional_lost=true,
                _=>{},
            }
        }
        for (range,rule) in pending.into_iter().rev() {if w.model.add_conditional_formatting(sheet as u32,&range,rule).is_err() {conditional_lost=true;}}
        if filter.is_none()&&recs.iter().any(|(id,_)|*id==0x009B) {filters_lost=true;}
        if remaining!=0 {conditional_lost=true;}
        if let Some(f)=filter {w.filters.insert(name,f);}
    }Ok((filters_lost,conditional_lost))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;
    use pureoffice_opc::cfb_read::Cfb;
    use std::io::{Read,Write};
    fn raw(bytes:&[u8]) -> Vec<(u16,Vec<u8>)> {
        let c=Cfb::open(bytes).unwrap();let stream=c.stream("Workbook").unwrap();let mut result=vec![];let mut p=0;
        while p+4<=stream.len() {let n=usize::from(u16_at(&stream,p+2));if p+4+n>stream.len() {break;}result.push((u16_at(&stream,p),stream[p+4..p+4+n].to_vec()));p+=4+n;}result
    }
    fn cf_state(w:&Workbook) -> Vec<(String,String,Dxf)> {w.cf_list(0).into_iter().map(|mut r|{if let CfRule::Formula {formula,..}=&mut r.cf_rule {*formula=formula.trim_start_matches('=').to_string();}(r.range,format!("{:?}",r.cf_rule),w.model.get_model().get_dxf_for_conditional_formatting(0,r.index).unwrap().unwrap())}).collect()}
    fn hidden(w:&Workbook) -> Vec<i32> {w.model.get_model().workbook.worksheets[0].rows.iter().filter(|r|r.hidden).map(|r|r.r).collect()}

    #[test]
    fn xls_cf_overlapping_string_formula_fill_and_cellis_roundtrip() {
        let mut w=Workbook::new("overlap");
        for (c,v) in [(1,"Region"),(2,"Sales"),(3,"Flag"),(4,"Data bar")] {w.model.set_user_input(0,1,c,v).unwrap();}
        for (i,(region,sales,flag)) in [("North",20,"N"),("South",80,"N"),("East",90,"Y"),("North",70,"Y"),("West",10,"N"),("South",40,"Y"),("East",60,"N"),("North",50,"N"),("South",95,"N"),("West",30,"Y")].into_iter().enumerate() {
            let row=i as i32+2;for (c,v) in [(1,region.to_string()),(2,sales.to_string()),(3,flag.into()),(4,((i+1)*10).to_string())] {w.model.set_user_input(0,row,c,&v).unwrap();}
        }
        w.filters.insert("Sheet1".into(),AutoFilter {range:(1,1,11,3),cols:vec![]});w.filter_values(1,Some(["North","South"].into_iter().map(str::to_string).collect())).unwrap();
        w.model.add_conditional_formatting(0,"D2:D11",CfRuleInput::DataBar {min:None,max:None,positive_color:Color::Rgb("#638EC6".into()),negative_color:Color::Rgb("#FF0000".into()),is_gradient:true,show_value:true}).unwrap();
        w.model.add_conditional_formatting(0,"A2:C11",CfRuleInput::Formula {formula:"=$C2=\"Y\"".into(),format:crate::fill_style(Some("#E2F0D9"),None),stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"B2:B11",CfRuleInput::CellIs {operator:ValueOperator::GreaterThan,formula:"50".into(),formula2:None,format:Dxf {font:Some(DxfFont {b:Some(true),color:Color::Rgb("#CC0000".into()),..Default::default()}),fill:Some(Fill {color:Color::Rgb("#FFE0E0".into())}),..Default::default()},stop_if_true:true}).unwrap();
        let mut w=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"source").unwrap();
        let planned=|w:&Workbook|cf_plan(w,0).groups.into_iter().map(|g|(g.ranges,g.rules.into_iter().map(|r|(r.kind,r.op,r.a,r.b,r.dxf)).collect::<Vec<_>>())).collect::<Vec<_>>();
        let appearance=|w:&Workbook|(2..=11).flat_map(|r|(1..=3).map(move |c|{let s=w.model.get_model().get_extended_style_for_cell(0,r,c).unwrap().style;(s.fill.color,s.font.b,s.font.color)})).collect::<Vec<_>>();
        let expected=planned(&w);let rendered=appearance(&w);assert_eq!(expected.len(),2);assert!(w.compatibility_report(FileKind::Xls).has("sheet.conditional"));
        let bytes=w.save(FileKind::Xls).unwrap();let rs=raw(&bytes);let headers:Vec<_>=rs.iter().filter(|r|r.0==0x01B0).map(|r|&r.1).collect();let rules:Vec<_>=rs.iter().filter(|r|r.0==0x01B1).map(|r|&r.1).collect();
        assert_eq!(headers.len(),2);assert_eq!(rules.len(),2);assert_eq!(read_ref8(&headers[0][14..]),Some((2,2,11,2)));assert_eq!(read_ref8(&headers[1][14..]),Some((2,1,11,3)));assert_eq!((u16_at(headers[0],2),u16_at(headers[1],2)),(1,3));
        let f=rules[1];assert_eq!(&f[..2],&[2,0]);assert_eq!(u32_at(f,6)&0x34000000,0x20000000);assert_eq!(u16_at(f,12),1<<10);assert_eq!(u16_at(f,14)>>7,64);assert_eq!(&f[16..],&[0x4C,0,0,2,0x80,0x17,1,1,0x59,0,0x0B]);
        let palette=&rs.iter().find(|r|r.0==0x0092).unwrap().1;let at=2+(usize::from(u16_at(f,14)&127)-8)*4;assert_eq!(&palette[at..at+3],&[0xE2,0xF0,0xD9]);
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"overlap").unwrap();assert_eq!(planned(&w),expected);assert_eq!(appearance(&w),rendered);assert_eq!(hidden(&w),[4,6,8,11]);assert_eq!(w.cf_list(0).len(),2);assert!(!w.compatibility_report(FileKind::Xls).has("sheet.conditional"));}
        w.model.set_user_input(0,7,3,"N").unwrap();w.model.set_user_input(0,3,3,"Y").unwrap();w.model.evaluate();assert_eq!(w.model.get_model().get_extended_style_for_cell(0,7,1).unwrap().style.fill.color,Color::None);assert_eq!(w.model.get_model().get_extended_style_for_cell(0,3,1).unwrap().style.fill.color,Color::Rgb("#E2F0D9".into()));assert_eq!(w.model.get_model().get_extended_style_for_cell(0,3,2).unwrap().style.fill.color,Color::Rgb("#FFE0E0".into()));
        w.model.set_user_input(0,3,2,"25").unwrap();w.model.evaluate();let s=w.model.get_model().get_extended_style_for_cell(0,3,2).unwrap().style;assert_eq!(s.fill.color,Color::Rgb("#E2F0D9".into()));assert!(!s.font.b);
    }

    #[test]
    fn xls_cf_interleaved_overlapping_groups_preserve_priority() {
        let mut w=Workbook::new("priorities");for (r,n,flag) in [(2,"80","Y"),(3,"80","G"),(4,"20","Y")] {w.model.set_user_input(0,r,2,n).unwrap();w.model.set_user_input(0,r,3,flag).unwrap();}
        w.model.add_conditional_formatting(0,"A2:C4",CfRuleInput::Formula {formula:"$C2=\"Y\"".into(),format:crate::fill_style(Some("#0000FF"),None),stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"B2:B4",CfRuleInput::CellIs {operator:ValueOperator::GreaterThan,formula:"50".into(),formula2:None,format:crate::fill_style(Some("#FF0000"),None),stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"A2:C4",CfRuleInput::Formula {formula:"$C2=\"G\"".into(),format:crate::fill_style(Some("#00FF00"),None),stop_if_true:true}).unwrap();
        let expected=cf_state(&w);let rs=raw(&w.save(FileKind::Xls).unwrap());assert_eq!(rs.iter().filter(|r|r.0==0x01B0).map(|r|read_ref8(&r.1[14..]).unwrap()).collect::<Vec<_>>(),[(2,1,4,3),(2,2,4,2),(2,1,4,3)]);
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"priorities").unwrap();assert_eq!(cf_state(&w),expected);assert!(cf_plan(&w,0).losses.is_empty());for (r,color) in [(2,"#FF0000"),(3,"#00FF00"),(4,"#0000FF")] {assert_eq!(w.model.get_model().get_extended_style_for_cell(0,r,2).unwrap().style.fill.color,Color::Rgb(color.into()));}}
    }

    #[test]
    fn xls_cf_consecutive_rules_split_at_three_without_loss() {
        let mut w=Workbook::new("blocks");w.model.set_user_input(0,2,1,"0").unwrap();w.model.set_user_input(0,3,1,"3").unwrap();
        for (i,color) in ["#00FF00","#FF0000","#0000FF","#FFFF00"].into_iter().enumerate() {w.model.add_conditional_formatting(0,"A2:A3",CfRuleInput::Formula {formula:format!("A2>={i}"),format:crate::fill_style(Some(color),None),stop_if_true:true}).unwrap();}
        let expected=cf_state(&w);let rs=raw(&w.save(FileKind::Xls).unwrap());assert_eq!(rs.iter().filter(|r|r.0==0x01B0).map(|r|u16_at(&r.1,0)).collect::<Vec<_>>(),[3,1]);assert_eq!(rs.iter().filter(|r|r.0==0x01B1).count(),4);
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"blocks").unwrap();assert_eq!(cf_state(&w),expected);assert!(!w.compatibility_report(FileKind::Xls).has("sheet.conditional"));assert_eq!(w.model.get_model().get_extended_style_for_cell(0,2,1).unwrap().style.fill.color,Color::Rgb("#00FF00".into()));assert_eq!(w.model.get_model().get_extended_style_for_cell(0,3,1).unwrap().style.fill.color,Color::Rgb("#FFFF00".into()));}
    }

    #[test]
    fn xls_filters_records_live_criteria_rows_and_xlsx_roundtrip() {
        let mut w=Workbook::new("filters");
        for (r,a,b) in [(1,"Group","Value"),(2,"中?","1"),(3,"x","4"),(4,"中?","6"),(5,"","9")] {w.model.set_user_input(0,r,1,a).unwrap();w.model.set_user_input(0,r,2,b).unwrap();}
        w.filters.insert("Sheet1".into(),AutoFilter {range:(1,1,5,2),cols:vec![]});
        w.filter_values(1,Some(["","中?"].into_iter().map(str::to_string).collect())).unwrap();w.filter_custom(2,Some((Cmp::Ge,"3".into()))).unwrap();
        assert_eq!(hidden(&w),[2,3]);let expected=w.filters.clone();
        w.model.new_sheet().unwrap();w.filters.insert("Sheet2".into(),AutoFilter {range:(2,3,9,4),cols:vec![]});let expected2=w.filters["Sheet2"].clone();
        let bytes=w.save(FileKind::Xls).unwrap();let rs=raw(&bytes);assert_eq!(rs.iter().filter(|r|r.0==0x009D).count(),2);assert_eq!(rs.iter().filter(|r|r.0==0x009E).count(),2);assert_eq!(rs.iter().filter(|r|r.0==0x009B).count(),1);
        let names:Vec<_>=rs.iter().filter(|r|r.0==0x18).collect();assert_eq!(names.len(),2);assert!(names.iter().all(|r|r.1[0]==0x21&&r.1[15]==13));assert_eq!(u16_at(&names[1].1,8),2);
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.filters"));assert!(!w.compatibility_report(FileKind::Xls).has("sheet.names"));
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"filters").unwrap();assert_eq!(w.filters["Sheet1"],expected["Sheet1"]);assert_eq!(w.filters["Sheet2"],expected2);assert_eq!(hidden(&w),[2,3]);}
        w.model.set_selected_sheet(0).unwrap();w.filter_custom(2,Some((Cmp::Ge,"8".into()))).unwrap();assert_eq!(hidden(&w),[2,3,4]);
    }

    #[test]
    fn xls_cf_rules_differential_formats_relative_names_multi_range_and_xlsx() {
        let mut w=Workbook::new("cf");for (r,v) in [(2,"2"),(3,"5"),(4,"7")] {w.model.set_user_input(0,r,2,v).unwrap();}w.model.set_user_input(0,1,8,"3").unwrap();w.model.new_defined_name("Rate",None,"Sheet1!$H$1").unwrap();
        let border=Border {top:Some(BorderItem {style:BorderStyle::Dotted,color:Color::Rgb("#003566".into())}),diagonal:Some(BorderItem {style:BorderStyle::Double,color:Color::Rgb("#FF0000".into())}),diagonal_up:true,..Default::default()};
        let format=Dxf {font:Some(DxfFont {b:Some(true),i:Some(false),strike:Some(true),u:Some(true),sz:Some(14),color:Color::Rgb("#123456".into())}),fill:Some(Fill {color:Color::Rgb("#FFEB9C".into())}),border:Some(border),..Default::default()};
        w.model.add_conditional_formatting(0,"B2:B4",CfRuleInput::Formula {formula:"B2>Rate".into(),format:format.clone(),stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"B2:B4",CfRuleInput::CellIs {operator:ValueOperator::Between,formula:"1".into(),formula2:Some("2".into()),format:crate::fill_style(Some("#C6EFCE"),None),stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"D4:D6 B10:D10",CfRuleInput::Formula {formula:"AND(D4>$H$1,$A4<>0)".into(),format:crate::fill_style(Some("#00FF00"),None),stop_if_true:true}).unwrap();w.model.evaluate();
        let expected=cf_state(&w);let bytes=w.save(FileKind::Xls).unwrap();let rs=raw(&bytes);assert_eq!(rs.iter().filter(|r|r.0==0x01B0).count(),2);assert_eq!(rs.iter().filter(|r|r.0==0x01B1).count(),3);
        let first=&rs.iter().find(|r|r.0==0x01B1&&u32_at(&r.1,6)&0x04000000!=0).unwrap().1;assert_eq!(&first[..2],&[2,0]);assert_eq!(u32_at(first,6)&0x34000000,0x34000000);let at=12+118+8+4;assert_eq!(&first[at..at+5],&[0x4C,0,0,0,0xC0]);
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.conditional"));
        for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"cf").unwrap();assert_eq!(cf_state(&w),expected);}
        assert_eq!(w.model.get_model().get_extended_style_for_cell(0,3,2).unwrap().style.fill.color,format.fill.unwrap().color);
        w.model.set_user_input(0,3,2,"0").unwrap();w.model.evaluate();assert_eq!(cf_state(&w),expected);assert_eq!(w.model.get_model().get_extended_style_for_cell(0,3,2).unwrap().style.fill.color,Color::None);
    }

    #[test]
    fn xls_rules_unsupported_subsets_warn_and_supported_parts_are_written() {
        let mut w=Workbook::new("unsupported");w.filters.insert("Sheet1".into(),AutoFilter {range:(1,1,4,3),cols:vec![FilterCol::Dynamic {col:0,kind:"today".into()},FilterCol::Values {col:1,values:["a","b","c"].into_iter().map(str::to_string).collect()},FilterCol::Top10 {col:2,val:2.,top:false,percent:false}]});
        w.model.add_conditional_formatting(0,"A2:A4",CfRuleInput::DataBar {min:None,max:None,positive_color:Color::Rgb("#FF0000".into()),negative_color:Color::Rgb("#0000FF".into()),is_gradient:false,show_value:true}).unwrap();
        w.model.add_conditional_formatting(0,"B2:B4",CfRuleInput::CellIs {operator:ValueOperator::GreaterThan,formula:"0".into(),formula2:None,format:crate::fill_style(Some("#FFFF00"),None),stop_if_true:false}).unwrap();
        let report=w.compatibility_report(FileKind::Xls);assert!(report.has("sheet.filters"));assert!(report.has("sheet.conditional"));let bytes=w.save(FileKind::Xls).unwrap();let rs=raw(&bytes);assert_eq!(rs.iter().filter(|r|r.0==0x009E).count(),1);assert_eq!(rs.iter().filter(|r|r.0==0x01B1).count(),1);
        let back=Workbook::open(&bytes,FileKind::Xls,"supported").unwrap();assert!(matches!(back.filters["Sheet1"].cols[0],FilterCol::Top10 {top:false,val:2.,..}));assert_eq!(back.cf_list(0).len(),1);
    }

    #[test]
    fn xls_rules_empty_malformed_cf12_and_boundary_ranges() {
        let mut w=Workbook::new("boundary");assert!(cf_records(&w,0,|_|None).is_empty());assert!(filter_records(&w,0).0.is_empty());assert!(cf_tokens(&[0x4C,0],(0,0),false).is_none());assert!(read_cf(&[],&[0;56],(0,0),|_|None).is_none());
        w.model.add_conditional_formatting(0,"IV65536",CfRuleInput::Formula {formula:"$A1>0".into(),format:crate::fill_style(Some("#00FF00"),None),stop_if_true:true}).unwrap();
        let bytes=w.save(FileKind::Xls).unwrap();let back=Workbook::open(&bytes,FileKind::Xls,"boundary").unwrap();assert_eq!(cf_state(&w),cf_state(&back));
        let mut c=cfb::CompoundFile::open(std::io::Cursor::new(bytes)).unwrap();let mut stream=vec![];c.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();let mut p=0;
        while p+4<=stream.len() {
            let n=usize::from(u16_at(&stream,p+2));
            if u16_at(&stream,p)==0x01B0 {put16(&mut stream,p,0x0879);}
            if u16_at(&stream,p)==0x01B1 {put16(&mut stream,p,0x087A);break;}p+=4+n;
        }
        {let mut s=c.open_stream("/Workbook").unwrap();s.write_all(&stream).unwrap();}c.flush().unwrap();let bad=c.into_inner().into_inner();let back=Workbook::open(&bad,FileKind::Xls,"CF12").unwrap();assert!(back.cf_list(0).is_empty());assert!(back.compatibility_report(FileKind::Xlsx).has("sheet.conditional"));
    }

    #[test]
    fn xls_cf_all_comparisons_and_border_styles_and_oversized_rule() {
        let mut w=Workbook::new("operators");
        let operators=[ValueOperator::Between,ValueOperator::NotBetween,ValueOperator::Equal,ValueOperator::NotEqual,ValueOperator::GreaterThan,ValueOperator::LessThan,ValueOperator::GreaterThanOrEqual,ValueOperator::LessThanOrEqual];
        let styles=[BorderStyle::Thin,BorderStyle::Medium,BorderStyle::Dotted,BorderStyle::Thick,BorderStyle::Double,BorderStyle::MediumDashed,BorderStyle::MediumDashDot,BorderStyle::MediumDashDotDot,BorderStyle::SlantDashDot];
        for (i,style) in styles.into_iter().enumerate() {let col=crate::column_name(i as i32+3);let operator=operators[i%8].clone();let formula2=matches!(operator,ValueOperator::Between|ValueOperator::NotBetween).then(||"4".to_string());let format=Dxf {border:Some(Border {left:Some(BorderItem {style,color:Color::None}),..Default::default()}),..Default::default()};w.model.add_conditional_formatting(0,&format!("{col}2:{col}3"),CfRuleInput::CellIs {operator,formula:"2".into(),formula2,format,stop_if_true:true}).unwrap();}
        let expected=cf_state(&w);for kind in [FileKind::Xls,FileKind::Xls,FileKind::Xlsx] {w=Workbook::open(&w.save(kind).unwrap(),kind,"operators").unwrap();assert_eq!(cf_state(&w),expected);}
        let formula=format!("SUM({})",vec![format!("\"{}\"","中".repeat(255));20].join(","));
        let mut huge=Workbook::new("huge");huge.model.add_conditional_formatting(0,"A1",CfRuleInput::Formula {formula,format:crate::fill_style(Some("#FFFF00"),None),stop_if_true:true}).unwrap();assert!(cf_records(&huge,0,|_|Some(8)).is_empty());assert!(huge.compatibility_report(FileKind::Xls).has("sheet.conditional"));
    }

    #[test]
    fn xls_cf_short_palette_retains_defaults_and_nested_records_are_ignored() {
        let mut w=Workbook::new("palette");w.model.add_conditional_formatting(0,"A1",CfRuleInput::Formula {formula:"1".into(),format:crate::fill_style(Some("#00FF00"),None),stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"B1",CfRuleInput::Formula {formula:"1".into(),format:crate::fill_style(Some("#000000"),None),stop_if_true:true}).unwrap();
        let bytes=w.save(FileKind::Xls).unwrap();let mut c=cfb::CompoundFile::open(std::io::Cursor::new(bytes)).unwrap();let mut stream=vec![];c.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();let mut p=0;
        while p+4<=stream.len() {let n=usize::from(u16_at(&stream,p+2));if u16_at(&stream,p)==0x0092 {put16(&mut stream,p+4,1);break;}p+=4+n;}
        {let mut s=c.open_stream("/Workbook").unwrap();s.write_all(&stream).unwrap();}c.flush().unwrap();let bytes=c.into_inner().into_inner();let back=Workbook::open(&bytes,FileKind::Xls,"palette").unwrap();assert_eq!(cf_state(&back).iter().find(|r|r.0=="A1").unwrap().2.fill.as_ref().unwrap().color,Color::Rgb("#FFFFFF".into()));
        let mut nested=vec![];for (id,data) in [(0x0809u16,&[0,6,0x20,0,0,0,0,0,0,0,0,0,0,0,0,0][..]),(0x01B1,&[1,2][..]),(0x009D,&[2,0][..]),(0x087A,&[][..]),(0x000A,&[][..])] {nested.extend_from_slice(&id.to_le_bytes());nested.extend_from_slice(&(data.len() as u16).to_le_bytes());nested.extend_from_slice(data);}
        let mut c=cfb::CompoundFile::open(std::io::Cursor::new(bytes)).unwrap();let mut stream=vec![];c.open_stream("/Workbook").unwrap().read_to_end(&mut stream).unwrap();let mut p=0;while p+4<=stream.len() {let n=usize::from(u16_at(&stream,p+2));if u16_at(&stream,p)==0x01B0 {break;}p+=4+n;}stream.splice(p..p,nested);
        {let mut s=c.open_stream("/Workbook").unwrap();s.write_all(&stream).unwrap();}c.flush().unwrap();let bytes=c.into_inner().into_inner();let back=Workbook::open(&bytes,FileKind::Xls,"nested").unwrap();assert_eq!(back.cf_list(0).len(),2);assert!(!back.compatibility_report(FileKind::Xlsx).has("sheet.conditional"));assert!(!back.compatibility_report(FileKind::Xlsx).has("sheet.filters"));
    }

    #[test]
    fn xls_filter_numeric_looking_text_remains_literal_and_custom_operators_roundtrip() {
        for values in [["01","1.0"],["NaN","inf"],["*?","~"]] {let original=FilterCol::Values {col:0,values:values.into_iter().map(str::to_string).collect()};let bytes=filter_column(&original).unwrap();assert_eq!(read_filter(&bytes,1),Some(original));}
        for op in [Cmp::Eq,Cmp::Ne,Cmp::Gt,Cmp::Ge,Cmp::Lt,Cmp::Le] {let original=FilterCol::Custom {col:0,op,val:"-3.25".into()};assert_eq!(read_filter(&filter_column(&original).unwrap(),1),Some(original));}
    }
}
