use crate::{doc::Error,model::Comment};

pub(crate) const OWNERS: usize=36;
pub(crate) const BOOKMARKS: usize=37;
pub(crate) const STARTS: usize=42;
pub(crate) const ENDS: usize=43;
pub(crate) const EXTRA: usize=112;

#[derive(Default)]
pub(crate) struct Annotations {
    pub comments: Vec<Comment>,
    pub ranges: Vec<(u32,u32,usize)>,
    pub legacy: bool,
}

fn bad() -> Error {Error::Corrupt("annotations")}
fn u16at(b:&[u8],p:usize) -> Result<u16,Error> {Ok(u16::from_le_bytes(b.get(p..p+2).ok_or_else(bad)?.try_into().unwrap()))}
fn u32at(b:&[u8],p:usize) -> Result<u32,Error> {Ok(u32::from_le_bytes(b.get(p..p+4).ok_or_else(bad)?.try_into().unwrap()))}

pub(crate) fn read(table:&[u8],pair:impl Fn(usize)->(u32,u32),story:&[u16],base:u32,ccp:u32,chars:&[(char,u32,u32)]) -> Result<Annotations,Error> {
    let part=|i| {let (at,len)=pair(i);if len==0 {return Ok(&[][..]);}table.get(at as usize..at.checked_add(len).ok_or_else(bad)? as usize).ok_or_else(bad)};
    let refs=part(4)?;let txt=part(5)?;
    if refs.is_empty()&&txt.is_empty() {return Ok(Annotations::default());}
    if refs.len()<4||txt.len()<4 {return Err(bad());}
    let legacy_n=(refs.len()-4)/6;
    let legacy=(refs.len()-4).is_multiple_of(6)&&legacy_n>0&&txt.len()==refs.len()
        &&u32at(txt,0)?==base&&u32at(txt,legacy_n*4)?==base.checked_add(story.len() as u32).ok_or_else(bad)?
        &&(0..legacy_n).all(|i|u16at(refs,(legacy_n+1)*4+i*2).ok()==Some(i as u16)&&u16at(txt,(legacy_n+1)*4+i*2).ok()==Some(i as u16));
    let count=if legacy {legacy_n} else {
        if !(refs.len()-4).is_multiple_of(34) {return Err(bad());}
        let n=(refs.len()-4)/34;
        if txt.len()!=(n+2)*4||u32at(txt,0)?!=0||u32at(txt,n*4)? as usize!=story.len().checked_sub(1).ok_or_else(bad)? {return Err(bad());}
        n
    };
    let mut out=Annotations {legacy,..Default::default()};
    let mut bodies=vec![];let mut previous=None;
    for i in 0..count {
        let cp=u32at(refs,i*4)?;
        if cp>=ccp||previous.is_some_and(|p|p>=cp)||chars.binary_search_by_key(&cp,|c|c.2).ok().is_none_or(|j|chars[j].0!='\u{05}') {return Err(bad());}
        previous=Some(cp);
        let a=u32at(txt,i*4)?.checked_sub(if legacy {base} else {0}).ok_or_else(bad)? as usize;
        let b=u32at(txt,(i+1)*4)?.checked_sub(if legacy {base} else {0}).ok_or_else(bad)? as usize;
        let range=story.get(a..b).ok_or_else(bad)?;let prefix=if legacy {&[2,5][..]} else {&[5][..]};
        if !range.starts_with(prefix)||range.len()<=prefix.len()||range.last()!=Some(&13) {return Err(bad());}
        let text=String::from_utf16(&range[prefix.len()..range.len()-1]).map_err(|_|bad())?;
        bodies.push(text.chars().filter_map(|c|match c {'\r'|'\u{0b}'=>Some('\n'),'\u{07}'=>Some('\t'),c if c<' '&&c!='\t'=>None,c=>Some(c)}).collect::<String>());
    }
    if legacy {
        out.comments=bodies.into_iter().enumerate().map(|(i,text)|Comment::new(format!("c{i}"),"","",text)).collect();
        return Ok(out);
    }
    let owner_bytes=part(OWNERS)?;let mut owners=vec![];let mut p=0;
    while p<owner_bytes.len() {
        let n=u16at(owner_bytes,p)? as usize;p+=2;
        if n>=56 {return Err(bad());}
        let bytes=owner_bytes.get(p..p+n*2).ok_or_else(bad)?;
        let units:Vec<_>=bytes.as_chunks::<2>().0.iter().map(|b|u16::from_le_bytes(*b)).collect();
        owners.push(String::from_utf16(&units).map_err(|_|bad())?);p+=n*2;
    }
    let bookmarks=part(BOOKMARKS)?;let starts=part(STARTS)?;let ends=part(ENDS)?;
    let mut ranges=std::collections::HashMap::new();
    if !bookmarks.is_empty() {
        let n=u16at(bookmarks,2)? as usize;
        if u16at(bookmarks,0)?!=0xffff||u16at(bookmarks,4)?!=10||bookmarks.len()!=6+n*12||starts.len()!=n*8+4||ends.len()!=(n+1)*4 {return Err(bad());}
        let mut used=std::collections::HashSet::new();
        for i in 0..n {
            let p=6+i*12;
            if u16at(bookmarks,p)?!=0||u16at(bookmarks,p+2)?!=0x100 {return Err(bad());}
            let tag=u32at(bookmarks,p+4)?;let end_index=u16at(starts,(n+1)*4+i*4)? as usize;
            if end_index>=n||!used.insert(end_index) {return Err(bad());}
            let a=u32at(starts,i*4)?;let b=u32at(ends,end_index*4)?;
            if a>b||b>ccp||ranges.insert(tag,(a,b)).is_some() {return Err(bad());}
            for cp in [a,b] {if cp!=ccp&&chars.binary_search_by_key(&cp,|c|c.2).is_err() {return Err(bad());}}
        }
    } else if !starts.is_empty()||!ends.is_empty() {return Err(bad());}
    let extra=part(EXTRA)?;
    if !extra.is_empty()&&extra.len()!=count*18 {return Err(bad());}
    for (i,body) in bodies.into_iter().enumerate() {
        let p=(count+1)*4+i*30;
        if u16at(refs,p)?>9 {return Err(bad());}
        let author=owners.get(u16at(refs,p+20)? as usize).ok_or_else(bad)?.clone();
        let date=if extra.is_empty() {String::new()} else {decode_date(u32at(extra,i*18)?)};
        let tag=u32at(refs,p+26)?;
        if tag!=u32::MAX {
            let &(a,b)=ranges.get(&tag).ok_or_else(bad)?;
            if a==b {return Err(bad());}
            out.ranges.push((a,b,i));
        }
        out.comments.push(Comment::new(format!("c{i}"),author,date,body));
    }
    Ok(out)
}

pub(crate) fn encode_date(s:&str) -> Option<u32> {
    if s.is_empty() {return Some(0);}
    let y:u32=s.get(..4)?.parse().ok()?;let m:u32=s.get(5..7)?.parse().ok()?;let d:u32=s.get(8..10)?.parse().ok()?;
    if s.get(4..5)?!="-"||s.get(7..8)?!="-"||!(1900..=2411).contains(&y)||!(1..=12).contains(&m)||d==0||d>crate::time::days_in_month(y as i64,m) {return None;}
    let (h,min)=if s.len()==10 {(0,0)} else {
        if !matches!(s.get(10..11)?,"T"|" ")||s.get(13..14)?!=":" {return None;}
        (s.get(11..13)?.parse::<u32>().ok()?,s.get(14..16)?.parse::<u32>().ok()?)
    };
    if h>23||min>59 {return None;}
    let weekday=(crate::time::weekday(y as i64,m,d)+1)%7;
    Some(min|(h<<6)|(d<<11)|(m<<16)|((y-1900)<<20)|(weekday<<29))
}

pub(crate) fn decode_date(value:u32) -> String {
    let min=value&63;let h=(value>>6)&31;let d=(value>>11)&31;let m=(value>>16)&15;let y=1900+((value>>20)&511);
    if min>59||h>23||!(1..=12).contains(&m)||d==0||d>crate::time::days_in_month(y as i64,m) {return String::new();}
    if h==0&&min==0 {format!("{y:04}-{m:02}-{d:02}")} else {format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:00")}
}

pub(crate) fn short_utf16(s:&str,limit:usize) -> Vec<u16> {
    let mut out=vec![];
    for c in s.chars() {if out.len()+c.len_utf16()>limit {break;}let mut buf=[0;2];out.extend_from_slice(c.encode_utf16(&mut buf));}
    out
}

pub(crate) fn tables(comments:&[Comment],refs:&[u32],ranges:&[(u32,u32)],ccp:u32) -> Vec<(usize,Vec<u8>)> {
    if comments.is_empty() {return vec![];}
    let mut owners:Vec<String>=vec![];let mut owner_bytes=vec![];let mut reference=vec![];let mut extra=vec![];
    for cp in refs {reference.extend_from_slice(&cp.to_le_bytes());}reference.extend_from_slice(&ccp.to_le_bytes());
    for (i,c) in comments.iter().enumerate() {
        let author=String::from_utf16(&short_utf16(&c.author,55)).unwrap();
        let owner=owners.iter().position(|s|s==&author).unwrap_or_else(|| {
            let units:Vec<_>=author.encode_utf16().collect();owner_bytes.extend_from_slice(&(units.len() as u16).to_le_bytes());
            for u in units {owner_bytes.extend_from_slice(&u.to_le_bytes());}owners.push(author);owners.len()-1
        });
        let initials=short_utf16(&c.author,9);reference.extend_from_slice(&(initials.len() as u16).to_le_bytes());
        for j in 0..9 {reference.extend_from_slice(&initials.get(j).copied().unwrap_or(0).to_le_bytes());}
        reference.extend_from_slice(&(owner as u16).to_le_bytes());reference.extend_from_slice(&[0;4]);
        let tag=if ranges[i].0==ranges[i].1 {u32::MAX} else {i as u32};reference.extend_from_slice(&tag.to_le_bytes());
        extra.extend_from_slice(&encode_date(&c.date).unwrap_or(0).to_le_bytes());extra.extend_from_slice(&[0;14]);
    }
    let mut result=vec![(4,reference),(OWNERS,owner_bytes),(EXTRA,extra)];
    let mut indices:Vec<_>=(0..ranges.len()).filter(|&i|ranges[i].0!=ranges[i].1).collect();indices.sort_by_key(|&i|ranges[i].0);
    if !indices.is_empty() {
        let n=indices.len();let mut end_order:Vec<_>=(0..n).collect();end_order.sort_by_key(|&j|ranges[indices[j]].1);
        let mut inverse=vec![0;n];for (j,&i) in end_order.iter().enumerate() {inverse[i]=j;}
        let mut sttbf=vec![];for u in [0xffff,n as u16,10] {sttbf.extend_from_slice(&u.to_le_bytes());}
        let mut starts=vec![];let mut ends=vec![];
        for &i in &indices {
            starts.extend_from_slice(&ranges[i].0.to_le_bytes());
            sttbf.extend_from_slice(&0u16.to_le_bytes());sttbf.extend_from_slice(&0x100u16.to_le_bytes());
            sttbf.extend_from_slice(&(i as u32).to_le_bytes());sttbf.extend_from_slice(&u32::MAX.to_le_bytes());
        }
        starts.extend_from_slice(&(ccp+1).to_le_bytes());
        for i in inverse {starts.extend_from_slice(&(i as u16).to_le_bytes());starts.extend_from_slice(&0x4000u16.to_le_bytes());}
        for i in end_order {ends.extend_from_slice(&ranges[indices[i]].1.to_le_bytes());}ends.extend_from_slice(&(ccp+1).to_le_bytes());
        result.extend([(BOOKMARKS,sttbf),(STARTS,starts),(ENDS,ends)]);
    }
    result
}
