//! PowerPoint 97–2003 (.ppt, and WPS's .dps) per [MS-PPT] and [MS-ODRAW].
//!
//! Reading follows Current User → UserEditAtom → persist directory to the
//! document and each slide container, and turns every OfficeArt shape into a
//! [`Shape`]: anchor, geometry, fill and line colours, and text (from its
//! client text box, or from the slide list when it is placeholder outline
//! text) with paragraph alignment and run bold / italic / underline / size.
//!
//! Writing starts from a blank document with one master (`assets/empty.ppt`,
//! from Apache POI, Apache-2.0) and adds a slide container per slide with the
//! shapes as text boxes or filled shapes, then rebuilds the persist
//! directory, the user edit and the Current User stream.

use crate::*;
use std::collections::{HashMap,HashSet};
use std::io::Write;

#[path="ppt_media.rs"]
mod media;
#[path="ppt_tables.rs"]
mod tables;
#[path="ppt_masters.rs"]
mod masters;
#[path="ppt_animation.rs"]
mod animation_import;
#[path="ppt_master_export.rs"]
mod master_export;
pub(crate) fn main_layout(p:&Presentation,layout:&str)->Option<String> {masters::main_layout(p,layout)}
#[cfg(test)]
#[path="ppt_fixtures.rs"]
mod fixtures;

const EMPTY: &[u8] = include_bytes!("../assets/empty.ppt");
/// EMU per master unit (576 per inch).
const EMU_PER_MU: f64 = 914400. / 576.;

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}
fn i16_at(b: &[u8], o: usize) -> i16 {
    u16_at(b, o) as i16
}

#[derive(Clone, Copy, Debug)]
struct Rec {
    ver: u16,
    inst: u16,
    ty: u16,
    /// Body start and end in the stream.
    start: usize,
    end: usize,
}

fn records(b: &[u8], mut o: usize, end: usize) -> Vec<Rec> {
    let mut v = vec![];
    let end=end.min(b.len());
    while o <= end && end-o>=8 && v.len()<100_000 {
        let vi = u16_at(b, o);
        let ty = u16_at(b, o + 2);
        let len = u32_at(b, o + 4) as usize;
        let Some(body_end)=(o+8).checked_add(len).filter(|e|*e<=end) else {break;};
        v.push(Rec { ver: vi & 0xF, inst: vi >> 4, ty, start: o + 8, end: body_end });
        o = body_end;
    }
    v
}

fn record_at(b:&[u8],o:usize)->Result<Rec,Error> {
    let header=b.get(o..o.saturating_add(8)).ok_or_else(||Error::Corrupt("truncated PPT record".into()))?;
    let end=o.checked_add(8).and_then(|s|s.checked_add(u32_at(header,4) as usize)).filter(|e|*e<=b.len()).ok_or_else(||Error::Corrupt("PPT record length".into()))?;
    Ok(Rec {ver:u16_at(header,0)&15,inst:u16_at(header,0)>>4,ty:u16_at(header,2),start:o+8,end})
}

fn validate_records(b:&[u8],start:usize,end:usize,depth:usize,budget:&mut usize)->Result<(),Error> {
    if depth>64 {return Err(Error::Corrupt("PPT nesting limit".into()));}
    let mut at=start;
    while at<end {
        if end-at<8 && b[at..end].iter().all(|n|*n==0) {break;}
        let r=record_at(b,at)?;
        if r.end>end||*budget==0 {return Err(Error::Corrupt("PPT container or record-count limit".into()));}*budget-=1;
        if r.ver==15 {validate_records(b,r.start,r.end,depth+1,budget)?;}
        at=r.end;
    }Ok(())
}

fn child(b: &[u8], r: &Rec, ty: u16) -> Option<Rec> {
    records(b, r.start, r.end).into_iter().find(|c| c.ty == ty)
}

fn find_deep(b: &[u8], r: &Rec, ty: u16, out: &mut Vec<Rec>) {
    for c in records(b, r.start, r.end) {
        if c.ty == ty {
            out.push(c);
        } else if c.ver == 0xF {
            find_deep(b, &c, ty, out);
        }
    }
}

/// Persist id → stream offset, newest edit first wins.
fn persist(doc: &[u8], mut edit: usize) -> Result<(HashMap<u32, usize>, u32),Error> {
    let mut map = HashMap::new();
    let mut doc_ref = 0;
    let mut guard = 0;
    let mut visited=HashSet::new();
    loop {
        if guard>=1000||!visited.insert(edit) {return Err(Error::Corrupt("cyclic or oversized PPT edit chain".into()));}
        let ue=record_at(doc,edit)?;
        if ue.ty!=0x0FF5||ue.end-ue.start<28 {return Err(Error::Corrupt("PPT user edit".into()));}
        let body = ue.start;
        if doc_ref == 0 {
            doc_ref = u32_at(doc, body + 16);
        }
        let dir = u32_at(doc, body + 12) as usize;
        let directory=record_at(doc,dir)?;
        if matches!(directory.ty,0x1771|0x1772) {
            let mut o = directory.start;
            while o<directory.end {
                if directory.end-o<4 {return Err(Error::Corrupt("PPT persist directory".into()));}
                let e = u32_at(doc, o);
                let (id, n) = (e & 0xFFFFF, e >> 20);
                if n==0||id==0||id+n>0x100000||directory.end-o-4<(n as usize)*4||map.len()+n as usize>65536 {return Err(Error::Corrupt("PPT persist limit".into()));}
                for k in 0..n {
                    let offset=u32_at(doc,o+4+k as usize*4) as usize;record_at(doc,offset)?;
                    map.entry(id + k).or_insert(offset);
                }
                o += 4 + n as usize * 4;
            }
        } else {return Err(Error::Corrupt("PPT persist directory type".into()));}
        let last = u32_at(doc, body + 8) as usize;
        if last == 0 {
            break;
        }
        edit = last;
        guard += 1;
    }
    Ok((map, doc_ref))
}

fn text_of(b: &[u8], r: &Rec) -> Option<String> {
    match r.ty {
        0x0FA0 => Some(String::from_utf16_lossy(&b[r.start..r.end].as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p)).collect::<Vec<_>>())),
        0x0FA8 => Some(b[r.start..r.end].iter().map(|&c| c as char).collect()),
        _ => None,
    }
}

/// Paragraphs from text plus its StyleTextPropAtom (alignment, bold,
/// italic, underline, size).
fn text_body(text: &str, style: Option<&[u8]>, def_size: f32) -> TextBody {
    text_body_inherited(text,style,def_size,&[])
}

fn text_body_inherited(text:&str,style:Option<&[u8]>,def_size:f32,defaults:&[masters::TextStyle])->TextBody {
    let chars: Vec<char> = text.chars().collect();
    let n = text.encode_utf16().count() + 1;
    let mut aligns = vec![Align::Left; n];
    let mut runs_props = vec![(false, false, false, None::<f32>, None::<Rgb>); n];
    let mut levels=vec![0u8;n];let mut bullets=vec![None;n];let mut masks=vec![0u32;n];let mut own_align=vec![false;n];
    if let Some(s) = style {
        let mut o = 0;
        let mut at = 0;
        while at < n && o + 10 <= s.len() {
            let count = u32_at(s, o) as usize;
            let mask = u32_at(s, o + 6);
            let level=u16_at(s,o+4).min(4) as u8;
            o += 10;
            let mut align = None;
            // PF fields in mask order; only alignment is used, the rest skipped.
            let mut bullet=None;
            let sizes: &[(u32, usize)] = &[(0x000F, 2), (0x0080, 2), (0x0010, 2), (0x0040, 2), (0x0020, 4), (0x0800, 2), (0x1000, 2), (0x2000, 2), (0x4000, 2), (0x0100, 2), (0x0400, 2), (0x8000, 2), (0x100000, 0), (0x10000, 2), (0x000E_0000, 2), (0x0020_0000, 2)];
            for &(bit, len) in sizes {
                if mask & bit != 0 {
                    if bit==15&&mask&1!=0 {bullet=Some(u16_at(s,o)&1!=0);}
                    if bit == 0x0800 {
                        align = Some(match u16_at(s, o) { 1 => Align::Center, 2 => Align::Right, 3 => Align::Justify, _ => Align::Left });
                    }
                    if bit == 0x100000 {
                        // tabStops: count then 4 bytes each.
                        o += 2 + u16_at(s, o) as usize * 4;
                    } else {
                        o += len;
                    }
                }
            }
            for i in at..at.saturating_add(count).min(n) {
                aligns[i]=align.unwrap_or(Align::Left);own_align[i]=align.is_some();levels[i]=level;bullets[i]=bullet;
            }
            at += count.max(1);
        }
        let mut at = 0;
        while at < n && o + 8 <= s.len() {
            let count = u32_at(s, o) as usize;
            let mask = u32_at(s, o + 4);
            o += 8;
            let (mut bold, mut italic, mut under, mut size, mut color) = (false, false, false, None, None);
            if mask & 0xFFFF != 0 && mask & 0x3EB7 != 0 {
                let st = u16_at(s, o);
                bold = st & 1 != 0;
                italic = st & 2 != 0;
                under = st & 4 != 0;
                o += 2;
            }
            for (bit, len) in [(0x10000u32, 2usize), (0x200000, 2), (0x400000, 2), (0x800000, 2)] {
                if mask & bit != 0 {
                    o += len;
                }
            }
            if mask & 0x20000 != 0 {
                size = Some(u16_at(s, o) as f32);
                o += 2;
            }
            if mask & 0x40000 != 0 {
                let c = u32_at(s, o);
                if c >> 24 == 0xFE {
                    color = Some(((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF));
                }
                o += 4;
            }
            if mask & 0x80000 != 0 {
                o += 2;
            }
            for r in runs_props.iter_mut().skip(at).take(count) {
                *r = (bold, italic, under, size, color);
            }
            for m in masks.iter_mut().skip(at).take(count) {*m=mask;}
            at += count.max(1);
        }
    }
    for i in 0..n {if let Some(d)=defaults.get(levels[i] as usize).or_else(||defaults.last()) {let (bold,_,_,size,color)=&mut runs_props[i];if masks[i]&1==0 {*bold=d.bold.unwrap_or(false);}
    if size.is_none() {*size=d.size;}
    if color.is_none() {*color=d.color;}
    if !own_align[i] {aligns[i]=d.align.unwrap_or(Align::Left);}
    if bullets[i].is_none() {bullets[i]=d.bullet;}}}
    let mut paras = vec![];
    let mut cur = Para { def_size, ..Default::default() };
    let mut run: Option<Run> = None;
    let mut first = true;
    let mut utf16=0;for ch in &chars {let i=utf16;utf16+=ch.len_utf16();
        if first {
            cur.align = aligns[i];
            cur.level=levels[i];cur.bullet=bullets[i].unwrap_or(false);cur.def_size=defaults.get(levels[i] as usize).and_then(|d|d.size).unwrap_or(def_size);
            first = false;
        }
        if *ch == '\r' || *ch == '\u{b}' {
            if *ch == '\u{b}' {
                if let Some(r) = run.take() {
                    cur.runs.push(r);
                }
                cur.runs.push(Run { text: "\n".into(), ..Default::default() });
                continue;
            }
            if let Some(r) = run.take() {
                cur.runs.push(r);
            }
            paras.push(std::mem::replace(&mut cur, Para { def_size, ..Default::default() }));
            first = true;
            continue;
        }
        let (bold, italic, underline, size, color) = runs_props[i];
        match &mut run {
            Some(r) if (r.bold, r.italic, r.underline, r.size, r.color) == (bold, italic, underline, size, color) => r.text.push(*ch),
            _ => {
                if let Some(r) = run.take() {
                    cur.runs.push(r);
                }
                run = Some(Run { text: ch.to_string(), size, bold, italic, underline, color, ..Default::default() });
            }
        }
    }
    if let Some(r) = run.take() {
        cur.runs.push(r);
    }
    paras.push(cur);
    TextBody { paras, anchor: Anchor::Top, scale: 1., color: 0, ..Default::default() }
}

/// MSOSPT shape types ↔ DrawingML presets.
const SPT: [(u16, &str); 23] = [
    (1, "rect"), (202, "rect"), (2, "roundRect"), (3, "ellipse"), (4, "diamond"), (5, "triangle"), (6, "rtTriangle"),
    (7, "parallelogram"), (8, "trapezoid"), (9, "hexagon"), (10, "octagon"), (11, "plus"), (12, "star5"),
    (13, "rightArrow"), (15, "homePlate"), (20, "line"), (55, "chevron"), (56, "pentagon"), (66, "leftArrow"),
    (67, "downArrow"), (68, "upArrow"), (69, "leftRightArrow"), (32, "straightConnector1"),
];

/// OfficeArt colour (0x00BBGGRR) → 0xRRGGBB.
fn ofa_color(v: u32) -> Option<Rgb> {
    if v >> 24 != 0 {
        return None;
    }
    Some(((v & 0xFF) << 16) | (v & 0xFF00) | ((v >> 16) & 0xFF))
}

/// 切换（.ppt）: `SlideShowSlideInfoAtom` (0x03F9). The standard atom's body
/// layout differs between producers, so we store our own compact mapping and
/// read it back with the same code; PowerPoint treats it as a slide-show hint.
fn transition_atom(t: Transition) -> Vec<u8> {
    let effect: u32 = match t.kind {
        TransitionKind::None => 0,
        TransitionKind::Fade => 1,
        TransitionKind::Wipe => 2,
        TransitionKind::Push => 3,
        TransitionKind::Cut => 4,
        TransitionKind::Cover => 5,
        TransitionKind::Split => 6,
        TransitionKind::Zoom => 7,
    };
    let speed: u8 = if t.speed >= 0.8 { 2 } else if t.speed <= 0.3 { 0 } else { 1 };
    let dir: u8 = match t.dir {
        crate::Direction::Left => 0,
        crate::Direction::Right => 1,
        crate::Direction::Up => 2,
        crate::Direction::Down => 3,
    };
    let mut body = effect.to_le_bytes().to_vec();
    body.push(speed);
    body.push(dir);
    // 自动换片 in tenths of a second; 0 = on click (older files wrote zero).
    let advance = t.advance.map(|s| (s * 10.).round().clamp(1., u16::MAX as f32) as u16).unwrap_or(0);
    body.extend_from_slice(&advance.to_le_bytes());
    rec(0, 0, 0x03F9, &body)
}

fn read_transition(b: &[u8], sc: &Rec) -> Transition {
    let Some(atom) = records(b, sc.start, sc.end).into_iter().find(|r| r.ty == 0x03F9) else { return Transition::default() };
    let effect = u32_at(b, atom.start);
    let kind = match effect {
        1 => TransitionKind::Fade,
        2 => TransitionKind::Wipe,
        3 => TransitionKind::Push,
        4 => TransitionKind::Cut,
        5 => TransitionKind::Cover,
        6 => TransitionKind::Split,
        7 => TransitionKind::Zoom,
        _ => TransitionKind::None,
    };
    let speed = match b.get(atom.start + 4).copied() {
        Some(2) => 1.0,
        Some(0) => 0.25,
        _ => 0.45,
    };
    let dir = match b.get(atom.start + 5).copied() {
        Some(1) => crate::Direction::Right,
        Some(2) => crate::Direction::Up,
        Some(3) => crate::Direction::Down,
        _ => crate::Direction::Left,
    };
    let advance = b.get(atom.start + 6..atom.start + 8).map(|v| u16::from_le_bytes([v[0], v[1]])).filter(|v| *v > 0).map(|v| v as f32 / 10.);
    Transition { kind, speed, dir, advance }
}

fn shape_of(b: &[u8], sp: &Rec, outline: &[String], id: &mut u32) -> Option<Shape> {
    let fsp = child(b, sp, 0xF00A)?;
    if fsp.end-fsp.start<8 {return None;}
    let kind = fsp.inst;
    let flags = u32_at(b, fsp.start + 4);
    if flags & 0x1 != 0 {
        return None; // the group / patriarch
    }
    let placeholder=masters::ph(b,sp);let anchor = child(b, sp, 0xF010).or_else(|| child(b, sp, 0xF00F));
    if anchor.is_none()&&placeholder.is_none() {return None;}let empty=Rec {start:0,end:0,ty:0,inst:0,ver:0};let anchor=anchor.as_ref().unwrap_or(&empty);
    if anchor.end-anchor.start<8&&placeholder.is_none() {return None;}
    let (top, left, right, bottom) = if anchor.end==anchor.start {(0,0,0,0)} else if anchor.end - anchor.start >= 16 {
        (u32_at(b, anchor.start + 4) as i32 as i64, u32_at(b, anchor.start) as i32 as i64, u32_at(b, anchor.start + 8) as i32 as i64, u32_at(b, anchor.start + 12) as i32 as i64)
    } else {
        (i16_at(b, anchor.start) as i64, i16_at(b, anchor.start + 2) as i64, i16_at(b, anchor.start + 4) as i64, i16_at(b, anchor.start + 6) as i64)
    };
    let mu = |v: i64| (v as f64 * EMU_PER_MU) as i64;
    let geom = SPT.iter().find(|x| x.0 == kind).map(|x| x.1).unwrap_or("rect");
    *id += 1;
    let mut s = Shape::new(*id, &format!("Shape {}", *id), geom, (mu(left), mu(top), mu(right - left), mu(bottom - top)));
    s.id=u32_at(b,fsp.start);s.ph=placeholder;
    s.dirty = false;
    s.flip_h = flags & 0x40 != 0;
    s.flip_v = flags & 0x80 != 0;
    // FOPT: fill and line.
    let mut text_anchor=None;
    if let Some(opt) = child(b, sp, 0xF00B) {
        let n = opt.inst as usize;
        if opt.end-opt.start<n*6 {return None;}
        let mut filled = kind != 202;
        let mut lined = kind != 202;
        let (mut fill, mut line, mut lw) = (None, None, None);
        for k in 0..n {
            let o = opt.start + k * 6;
            let pid = u16_at(b, o) & 0x3FFF;
            let val = u32_at(b, o + 2);
            match pid {
                0x0087 => text_anchor=Some(match val {1|4=>Anchor::Middle,2|5|7=>Anchor::Bottom,_=>Anchor::Top}),
                0x0181 => fill = ofa_color(val),
                0x01C0 => line = ofa_color(val),
                0x0004 => s.rot = val as i32 as f32 / 65536.,
                0x01CB => lw = Some(val as f32 / EMU_PER_PT as f32),
                0x01D1 => s.arrow = val != 0,
                0x01BF => filled = val & 0x0010_0000 == 0 || val & 0x10 != 0,
                0x01FF => lined = val & 0x0008_0000 == 0 || val & 0x8 != 0,
                0x0104 => s.image=Some(format!("legacy-ppt:{val}")),
                0x0186 if kind!=75 => s.image=Some(format!("legacy-ppt:{val}")),
                _ => {}
            }
        }
        s.fill = if filled { fill.or(Some(0xFFFFFF)).filter(|_| fill.is_some()) } else { None };
        s.line = if lined { line.map(|c| (c, lw.unwrap_or(0.75))) } else { None };
    }
    let texts = child(b, sp, 0xF00D);
    let mut text: Option<String> = None;
    let mut style: Option<Vec<u8>> = None;
    if let Some(t) = &texts {
        for r in records(b, t.start, t.end) {
            if let Some(x) = text_of(b, &r) {
                text = Some(x);
            }
            if r.ty == 0x0FA1 {
                style = Some(b[r.start..r.end].to_vec());
            }
            if r.ty == 0x0F9E {
                text = outline.get(u32_at(b, r.start) as usize).cloned();
            }
        }
    }
    let ph = child(b, sp, 0xF011).and_then(|cd| child(b, &cd, 0x0BC3)).filter(|p|p.end-p.start>=8).map(|p| b[p.start + 4]);
    let is_title = matches!(ph, Some(0x0D) | Some(0x0F) | Some(0x11));
    if let Some(t) = text {
        let mut tb = text_body(&t, style.as_deref(), if is_title { 40. } else { 20. });
        if is_title {
            tb.anchor = Anchor::Middle;
        }
        if let Some(anchor)=text_anchor {tb.anchor=anchor;}
        s.text = Some(tb);
    }
    if kind == 75 {
        s.kind = Kind::Picture;
        if let Some(opt)=child(b,sp,0xF00B) {
            let mut crop=[0i32;4];
            for k in 0..usize::from(opt.inst) {let at=opt.start+k*6;let pid=u16_at(b,at)&0x3FFF;if (0x0100..=0x0103).contains(&pid) {crop[(pid-0x0100) as usize]=u32_at(b,at+2) as i32;}}
            let pct=|fixed:i32|(f64::from(fixed)*100000./65536.).round() as i64;
            s.raw=format!("<a:srcRect t=\"{}\" b=\"{}\" l=\"{}\" r=\"{}\"/>",pct(crop[0]),pct(crop[1]),pct(crop[2]),pct(crop[3]));
        }
    }
    Some(s)
}

/// Walk an Escher drawing tree: sp containers become shapes, nested
/// `msofbtSpgrContainer` (0xF003) children become a `Kind::Group` whose frame
/// is the union of its children.
fn read_tree(b: &[u8], dr: &Rec, outline: &[String], id: &mut u32) -> Vec<Shape> {
    // drawing container (0xF002) → root shape group (0xF003) → level.
    for c in records(b, dr.start, dr.end) {
        if c.ty == 0xF002 {
            for g in records(b, c.start, c.end) {
                if g.ty == 0xF003 {
                    return read_level(b, &g, outline, id);
                }
            }
        }
    }
    vec![]
}

fn read_level(b: &[u8], parent: &Rec, outline: &[String], id: &mut u32) -> Vec<Shape> {
    let mut out = vec![];
    for c in records(b, parent.start, parent.end) {
        match c.ty {
            0xF004 => {
                if let Some(s) = shape_of(b, &c, outline, id) {
                    out.push(s);
                }
            }
            0xF003 => {
                let kids = read_level(b, &c, outline, id);
                if !kids.is_empty() {
                    let x = kids.iter().map(|s| s.x).min().unwrap_or(0);
                    let y = kids.iter().map(|s| s.y).min().unwrap_or(0);
                    let r = kids.iter().map(|s| s.x + s.w).max().unwrap_or(0);
                    let bt = kids.iter().map(|s| s.y + s.h).max().unwrap_or(0);
                    *id += 1;
                    let mut g = Shape::new(*id, &format!("Group {}", *id), "rect", (x, y, (r - x).max(1), (bt - y).max(1)));
                    g.kind = Kind::Group;
                    g.children = kids;
                    tables::read(b,&c,&mut g);
                    out.push(g);
                }
            }
            _ => {}
        }
    }
    out
}

/// Read a .ppt into a presentation (the shapes become editable text boxes
/// and shapes of a blank-layout deck).
pub fn import(bytes: &[u8]) -> Result<Presentation, Error> {
    let cfb = pureoffice_opc::cfb_read::Cfb::open(bytes).ok_or_else(|| Error::Corrupt("not a compound file".into()))?;
    let doc = cfb.stream("PowerPoint Document").ok_or_else(|| Error::Corrupt("no PowerPoint Document stream".into()))?;
    if doc.len()>128*1024*1024 {return Err(Error::Corrupt("PPT document size limit".into()));}
    validate_records(&doc,0,doc.len(),0,&mut 100_000)?;
    let cu = cfb.stream("Current User").unwrap_or_default();
    let edit = u32_at(&cu, 16) as usize;
    let (map, doc_ref) = persist(&doc, edit)?;
    let doc_at = *map.get(&doc_ref).ok_or_else(|| Error::Corrupt("document container".into()))?;
    let dc = records(&doc, doc_at, doc.len()).into_iter().next().filter(|r| r.ty == 0x03E8).ok_or_else(|| Error::Corrupt("document container".into()))?;
    let size = child(&doc, &dc, 0x03E9).map(|a| (u32_at(&doc, a.start) as i64, u32_at(&doc, a.start + 4) as i64)).unwrap_or((5760, 4320));
    let mut p = Presentation::new();
    p.set_size((size.0 as f64 * EMU_PER_MU) as i64, (size.1 as f64 * EMU_PER_MU) as i64);
    p.slides.clear();
    let slwt = records(&doc, dc.start, dc.end).into_iter().find(|r| r.ty == 0x0FF0 && r.inst == 0);
    let mut entries: Vec<(u32,u32, Vec<String>)> = vec![];
    if let Some(l) = slwt {
        for r in records(&doc, l.start, l.end) {
            match r.ty {
                0x03F3 if r.end-r.start>=20 => entries.push((u32_at(&doc, r.start),u32_at(&doc,r.start+12), vec![])),
                0x0FA0 | 0x0FA8 => {
                    if let (Some(e), Some(t)) = (entries.last_mut(), text_of(&doc, &r)) {
                        e.2.push(t);
                    }
                }
                _ => {}
            }
        }
    }
    let layout = p.layouts().first().map(|l| l.0.clone());
    let pictures=cfb.stream("Pictures").unwrap_or_default();
    let images=media::read(&doc,&dc,&pictures);let mut warnings=vec![];
    let masters=masters::Masters::read(&doc,&dc,&map,&mut p,&images,&mut warnings);
    if !masters.items.is_empty() {if pictures.len()<=128*1024*1024 {p.pkg.put("pureoffice/legacy-master-pictures.bin",pictures.clone(),Some("application/octet-stream"));}else {warnings.push("母版原始图片流超过保留预算 / Source master picture stream exceeds preservation budget".into());}
    if let Some(dgg)=child(&doc,&dc,0x040B) {p.pkg.put("pureoffice/legacy-master-resources.bin",doc[dgg.start-8..dgg.end].to_vec(),Some("application/octet-stream"));}}
    let notes_list=records(&doc,dc.start,dc.end).into_iter().find(|r|r.ty==0x0FF0&&r.inst==2);
    let mut note_entries:Vec<(u32,u32,Vec<String>)>=vec![];
    if let Some(l)=notes_list {for r in records(&doc,l.start,l.end) {match r.ty {0x03F3 if r.end-r.start>=20=>note_entries.push((u32_at(&doc,r.start+12),u32_at(&doc,r.start),vec![])),0x0FA0|0x0FA8=>if let Some(entry)=note_entries.last_mut()&&let Some(t)=text_of(&doc,&r) {entry.2.push(t);},_=>{}}}}
    let notes:HashMap<u32,(u32,Vec<String>)>=note_entries.into_iter().map(|(id,persist,text)|(id,(persist,text))).collect();
    for (pid,slide_id, outline) in entries {
        let Some(&at) = map.get(&pid) else { continue };
        let Some(sc) = records(&doc, at, doc.len()).into_iter().next().filter(|r| r.ty == 0x03EE) else { continue };
        let ix = p.add_slide(None, layout.as_deref());
        p.slides[ix].shapes.clear();
        let mut sps = vec![];
        if let Some(dr) = child(&doc, &sc, 0x040C) {
            find_deep(&doc, &dr, 0xF004, &mut sps);
        }
        let mut id = 1;
        let mut shapes: Vec<Shape> = if let Some(dr) = child(&doc, &sc, 0x040C) {
            read_tree(&doc, &dr, &outline, &mut id)
        } else {
            sps.iter().filter_map(|sp| shape_of(&doc, sp, &outline, &mut id)).filter(|s| s.kind != Kind::Picture).collect()
        };
        let inherited_animations=masters.slide(&doc,&sc,&mut p,ix,&mut shapes,&images,&mut warnings);
        media::attach(&mut p,ix,&mut shapes,&images,&mut warnings);
        let animations=animation_import::read_slide(&doc,&sc,&shapes,inherited_animations);
        let note_id=child(&doc,&sc,0x03EF).filter(|r|r.end-r.start>=20).map(|r|u32_at(&doc,r.start+16)).unwrap_or(0);
        if note_id!=0 {
            let note=notes.get(&note_id).and_then(|entry|map.get(&entry.0)).and_then(|at|record_at(&doc,*at).ok()).filter(|r|r.ty==0x03F0);
            if let Some(note)=note.filter(|r|child(&doc,r,0x03F1).is_some_and(|a|a.end-a.start>=6&&u32_at(&doc,a.start)==slide_id)) {
                let mut bodies=vec![];find_deep(&doc,&note,0xF004,&mut bodies);
                let mut texts=vec![];
                for sp in bodies {
                    let ph=child(&doc,&sp,0xF011).and_then(|r|child(&doc,&r,0x0BC3)).filter(|r|r.end-r.start>=8).map(|r|doc[r.start+4]);
                    if let Some(textbox)=child(&doc,&sp,0xF00D) {
                        let body=ph.map(|p|p==12).unwrap_or_else(||child(&doc,&textbox,0x0F9F).is_some_and(|r|r.end-r.start>=4&&u32_at(&doc,r.start)==6));
                        if body {for r in records(&doc,textbox.start,textbox.end) {
                            let text=if r.ty==0x0F9E&&r.end-r.start>=4 {notes.get(&note_id).and_then(|entry|entry.1.get(u32_at(&doc,r.start) as usize)).cloned()} else {text_of(&doc,&r)};
                            if let Some(text)=text {texts.push(text.replace('\r',"\n"));}
                        }}
                    }
                }
                p.slides[ix].notes=texts.join("\n");p.slides[ix].notes_dirty=true;
            } else {warnings.push(format!("幻灯片 {} 的备注关联无效 / Invalid notes association on slide {}",ix+1,ix+1));}
        }
        // 切换: our SlideShowSlideInfoAtom mapping (0x03F9).
        let transition = read_transition(&doc, &sc);
        let slide = &mut p.slides[ix];
        for mut s in shapes {
            s.dirty = true;
            slide.shapes.push(s);
        }
        slide.transition = transition;
        slide.dirty = true;
        slide.animations=animations;
        if !slide.animations.warnings.is_empty() {
            let warning=slide.animations.warnings.join("; ");
            slide.src=animation::set_legacy_warnings(&slide.src,&slide.animations.warnings)
                .ok_or_else(||Error::Corrupt("could not persist slide-local legacy animation warning".into()))?;
            warnings.push(format!("幻灯片 {} 动画：{} / Slide {} animation: {}",ix+1,warning,ix+1,warning));
        }
    }
    if notes_list.is_none()&&let Some(l) = records(&doc, dc.start, dc.end).into_iter().find(|r| r.ty == 0x0FF0 && r.inst == 6) {
        let mut notes: Vec<String> = vec![];
        for r in records(&doc, l.start, l.end) {
            match r.ty {
                0x0F9F => notes.push(String::new()),
                0x0FA0 | 0x0FA8 => {
                    if let (Some(last), Some(t)) = (notes.last_mut(), text_of(&doc, &r)) {
                        if !last.is_empty() {
                            last.push('\n');
                        }
                        last.push_str(&t);
                    }
                }
                _ => {}
            }
        }
        for (i, n) in notes.into_iter().enumerate() {
            if i < p.slides.len() {
                p.slides[i].notes = n;
                p.slides[i].notes_dirty=true;
            }
        }
    }
    if p.slides.is_empty() {
        p.add_slide(None, None);
    }
    media::warnings(&mut p,&warnings);
    Ok(p)
}

// ---- writing

fn rh(out: &mut Vec<u8>, ver: u16, inst: u16, ty: u16, body: &[u8]) {
    out.extend_from_slice(&(ver | (inst << 4)).to_le_bytes());
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
}

fn rec(ver: u16, inst: u16, ty: u16, body: &[u8]) -> Vec<u8> {
    let mut v = vec![];
    rh(&mut v, ver, inst, ty, body);
    v
}

fn mu(e: i64) -> i16 {
    (e as f64 / EMU_PER_MU).round().clamp(-32768., 32767.) as i16
}

fn bgr(c: Rgb) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

fn text_box(s: &Shape, spid: u32, child_shape:bool,master:bool) -> Vec<u8> {
    let ty: u16 = match (SPT.iter().find(|x| x.1 == s.geom && x.0 != 202), s.fill.is_some() || s.line.is_some()) {
        (Some(&(t, _)), _) if t != 1 => t,
        (_, true) => 1,
        _ => 202,
    };
    let mut body = vec![];
    let mut fsp = spid.to_le_bytes().to_vec();
    fsp.extend_from_slice(&(0x0000_0A00u32 | if child_shape {2} else {0} | if s.flip_h { 0x40 } else { 0 } | if s.flip_v { 0x80 } else { 0 }).to_le_bytes());
    rh(&mut body, 2, ty, 0xF00A, &fsp);
    let mut props: Vec<(u16, u32)> = vec![];
    match s.fill {
        Some(c) => {
            props.push((0x0181, bgr(c)));
            props.push((0x01BF, 0x0010_0010));
        }
        None => props.push((0x01BF, 0x0010_0000)),
    }
    if s.rot != 0. {
        props.push((0x0004, (s.rot * 65536.) as i32 as u32));
    }
    match s.line {
        Some((c, w)) => {
            props.push((0x01C0, bgr(c)));
            props.push((0x01CB, (w * EMU_PER_PT as f32) as u32));
            if s.arrow {
                props.push((0x01D1, 1));
            }
            props.push((0x01FF, 0x0008_0008));
        }
        None => props.push((0x01FF, 0x0008_0000)),
    }
    if let Some(t)=&s.text {props.push((0x0087,match t.anchor {Anchor::Top=>0,Anchor::Middle=>1,Anchor::Bottom=>2}));}
    props.sort_by_key(|(key,_)|*key&0x3FFF);
    let opt: Vec<u8> = props.iter().flat_map(|(p, v)| [p.to_le_bytes().to_vec(), v.to_le_bytes().to_vec()].concat()).collect();
    rh(&mut body, 3, props.len() as u16, 0xF00B, &opt);
    let anchor: Vec<u8> = [s.x,s.y,s.x+s.w,s.y+s.h].iter().flat_map(|v|if child_shape {((*v as f64/EMU_PER_MU).round() as i32).to_le_bytes()}else {i32::from(mu(*v)).to_le_bytes()}).collect();
    rh(&mut body, 0, 0, if child_shape {0xF00F} else {0xF010}, &anchor);
    if let Some(t) = &s.text {
        let mut tb = vec![];
        let text_type=match s.ph.as_ref().map(|p|p.0.as_str()) {Some("notesBody")=>2,Some("title")=>0,Some("body")=>1,Some("ctrTitle")=>6,Some("subTitle")=>5,_=>4u32};
        rh(&mut tb, 0, 0, 0x0F9F, &text_type.to_le_bytes());
        let mut text = String::new();
        let mut cf: Vec<(usize, &Run, f32)> = vec![];
let mut pf: Vec<(usize, &Para)> = vec![];
        for (i, p) in t.paras.iter().enumerate() {
            let start = text.encode_utf16().count();
            for r in &p.runs {
                let r_text = r.text.replace('\n', "\u{b}");
                text.push_str(&r_text);
cf.push((r_text.encode_utf16().count(), r, p.def_size));
            }
            if i + 1 < t.paras.len() {
                text.push('\r');
                cf.push((1, &DEFAULT_RUN, p.def_size));
            }
pf.push((text.encode_utf16().count() - start + usize::from(i+1==t.paras.len()), p));
        }
        let u: Vec<u8> = text.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        rh(&mut tb, 0, 0, 0x0FA0, &u);
        // StyleTextPropAtom: paragraph runs, then character runs.
        let mut st = vec![];
        for (n, p) in &pf {
            st.extend_from_slice(&(*n as u32).to_le_bytes());
            st.extend_from_slice(&u16::from(p.level.min(4)).to_le_bytes());
            st.extend_from_slice(&0x0801u32.to_le_bytes());
            st.extend_from_slice(&u16::from(p.bullet).to_le_bytes());
            st.extend_from_slice(&(match p.align { Align::Left => 0u16, Align::Center => 1, Align::Right => 2, Align::Justify => 3 }).to_le_bytes());
        }
        let last = cf.len().saturating_sub(1);
        for (k, (n, r, def)) in cf.iter().enumerate() {
            let n = if k == last { n + 1 } else { *n };
            st.extend_from_slice(&(n as u32).to_le_bytes());
            let mask = 0x0000_0007u32 | 0x20000 | 0x40000;
            st.extend_from_slice(&mask.to_le_bytes());
            let style = r.bold as u16 | (r.italic as u16) << 1 | (r.underline as u16) << 2;
            st.extend_from_slice(&style.to_le_bytes());
            st.extend_from_slice(&(r.size.unwrap_or(*def).round() as u16).to_le_bytes());
            st.extend_from_slice(&(bgr(r.color.unwrap_or(t.color)) | 0xFE00_0000).to_le_bytes());
        }
        if cf.is_empty() {
            st.extend_from_slice(&1u32.to_le_bytes());
            st.extend_from_slice(&0u32.to_le_bytes());
        }
        rh(&mut tb, 0, 0, 0x0FA1, &st);
        rh(&mut body, 0xF, 0, 0xF00D, &tb);
    }
    if let Some((kind,idx))=&s.ph {
        let native=match kind.as_str() {"title"=>if master {1}else {13},"body"=>if master {2}else {14},"ctrTitle"=>if master {3}else {15},"subTitle"=>if master {4}else {16},"dt"=>7,"sldNum"=>8,"ftr"=>9,"hdr"=>10,"notesBody"=>12,_=>0};
        if native!=0 {let mut placeholder=idx.unwrap_or(0).to_le_bytes().to_vec();placeholder.extend_from_slice(&[native,0,0,0]);let data=rec(0,0,0x0BC3,&placeholder);rh(&mut body,15,0,0xF011,&data);}
    }
    rec(0xF, 0, 0xF004, &body)
}

static DEFAULT_RUN: Run = Run { text: String::new(), size: None, bold: false, italic: false, underline: false, color: None, font: None, strike: false, baseline: 0, highlight: None, link: None, field: None, spacing: 0, scheme: Hint(None) };

/// Escher shape tree: leaves become sp containers, 组合 becomes a nested
/// `msofbtSpgrContainer` (0xF003) so the structure survives the round-trip.
/// 表格 emits cell and border shapes with the table group metadata.
fn collect_tree(shapes: &[Shape], out: &mut Vec<u8>, spid: &mut u32, written: &mut u32,pictures:&media::ExportPlan,child_shape:bool,master:bool) {
    for sh in shapes {
        if matches!(sh.kind,Kind::Group|Kind::Table) {
            *spid+=1;
            let mu=|v:i64|(v as f64/EMU_PER_MU).round() as i32;
            let anchor:Vec<u8>=[mu(sh.x),mu(sh.y),mu(sh.x.saturating_add(sh.w)),mu(sh.y.saturating_add(sh.h))].iter().flat_map(|v|v.to_le_bytes()).collect();
            let mut inner=rec(1,0,0xF009,&anchor);
            let mut fsp=spid.to_le_bytes().to_vec();fsp.extend_from_slice(&(0xA01u32|if child_shape {2} else {0}).to_le_bytes());rh(&mut inner,2,0,0xF00A,&fsp);
            let client=if sh.kind==Kind::Table&&!child_shape {[self::mu(sh.y),self::mu(sh.x),self::mu(sh.x+sh.w),self::mu(sh.y+sh.h)].into_iter().flat_map(i16::to_le_bytes).collect::<Vec<_>>()} else {anchor.clone()};
            rh(&mut inner,0,0,if child_shape {0xF00F} else {0xF010},&client);
            if sh.kind==Kind::Table||!sh.table_losses.is_empty() {inner.extend_from_slice(&tables::metadata(sh));}
            let mut container=rec(15,0,0xF004,&inner);
            let cells=if sh.kind==Kind::Table {tables::cells(sh)} else {vec![]};
            collect_tree(if sh.kind==Kind::Table {&cells} else {&sh.children}, &mut container, spid, written,pictures,true,master);
            out.extend(rec(0xF, 0, 0xF003, &container));
            *written += 1;
            continue;
        }
        if sh.kind==Kind::Picture {
            if let Some(picture)=media::picture(sh,*spid+1,child_shape,pictures) {*spid+=1;out.extend_from_slice(&picture);*written+=1;}
            continue;
        }
        let s2 = sh.clone();
        if matches!(s2.kind, Kind::Shape | Kind::Table) {
            *spid += 1;
            let shape=text_box(&s2,*spid,child_shape,master);
            out.extend_from_slice(&shape);
            *written += 1;
        }
    }
}

pub(crate) fn picture_losses(p:&Presentation)->Vec<(String,String)> {media::export_plan(p).losses}
pub(crate) fn master_losses(p:&Presentation)->Vec<(String,String,bool)> {master_export::plan(p).losses}

pub(crate) fn validate_export(bytes:&[u8])->Result<(),String> {
    let file=pureoffice_opc::cfb_read::Cfb::open(bytes).ok_or("Invalid exported CFB")?;let doc=file.stream("PowerPoint Document").ok_or("Missing PowerPoint Document")?;
    validate_records(&doc,0,doc.len(),0,&mut 100_000).map_err(|e|format!("PPT 场景超出有界记录限制；请保存为 PPTX / PPT scene exceeds bounded record limits; save as PPTX: {e:?}"))
}

fn drawing_clusters(dgid:u32,start:u32,count:u32,clusters:&mut Vec<(u32,u32)>)->u32 {
    for cluster in 0..count.div_ceil(1024) {clusters.push((dgid,(count-cluster*1024).min(1024)));}
    start+count.div_ceil(1024)*1024
}

pub fn export(p: &Presentation) -> Vec<u8> {
    let masters=master_export::plan(p);let pictures=media::export_with_masters(p,&masters);
    let base = pureoffice_opc::cfb_read::Cfb::open(EMPTY).expect("empty.ppt");
    let src = base.stream("PowerPoint Document").expect("stream");
    let cu = base.stream("Current User").expect("current user");
    let top = records(&src, 0, src.len());
    let dc = top.iter().find(|r| r.ty == 0x03E8).copied().expect("document");
    let master = top.iter().find(|r| r.ty == 0x03F8).copied().expect("master");
    let scheme = child(&src, &master, 0x07F0).map(|r| src[r.start - 8..r.end].to_vec()).unwrap_or_default();
    let n = p.slides.len() as u32;
    // Master/layout objects precede the slides and notes in the persist directory.
    let mut slides: Vec<Vec<u8>> = vec![];
    let mut notes_pages=vec![];
    let mut idcls: Vec<(u32, u32)> = vec![];
    let mut total_shapes = 0u32;
    let mut next_cluster=1024;let (master_bytes,master_shapes,mut spid_max)=master_export::records(&masters,&mut next_cluster,&mut idcls,&pictures);let master_count=master_bytes.len() as u32;let slide_pid=2+master_count;total_shapes+=master_shapes;
    for (i, s) in p.slides.iter().enumerate() {
        let dgid=i as u32+master_count+1;let (drawing,count,highest)=master_export::drawing(&s.shapes,masters.backgrounds[i].as_ref(),dgid,&mut next_cluster,&mut idcls,&pictures,false);total_shapes+=count;spid_max=spid_max.max(highest);
        let mut body = vec![];
        let mut atom = 0x10u32.to_le_bytes().to_vec();
        atom.extend_from_slice(&[0; 8]);
        atom.extend_from_slice(&masters.slides[i].to_le_bytes());
        atom.extend_from_slice(&(256+n+i as u32).to_le_bytes());
        atom.extend_from_slice(&masters.flags[i].to_le_bytes());
        atom.extend_from_slice(&0u16.to_le_bytes());
        rh(&mut body, 2, 0, 0x03EF, &atom);
        body.extend_from_slice(&drawing);
        body.extend_from_slice(&scheme);
        body.extend_from_slice(&transition_atom(s.transition));
        slides.push(rec(0xF, 0, 0x03EE, &body));
        let notes_dgid=master_count+n+i as u32+1;let notes_spid=next_cluster;
        let mut patriarch=rec(1,0,0xF009,&[0;16]);
        let mut fsp=notes_spid.to_le_bytes().to_vec();fsp.extend_from_slice(&5u32.to_le_bytes());rh(&mut patriarch,2,0,0xF00A,&fsp);
        let mut tree=rec(15,0,0xF004,&patriarch);
        let mut shape=Shape::new(1,"Notes body","rect",(914400,914400,4572000,5486400));shape.ph=Some(("notesBody".into(),None));
        shape.text=Some(TextBody {paras:s.notes.split('\n').map(|text|Para {runs:vec![Run {text:text.into(),..Default::default()}],def_size:20.,..Default::default()}).collect(),scale:1.,..Default::default()});
        tree.extend_from_slice(&text_box(&shape,notes_spid+1,false,false));
        let mut fdg=2u32.to_le_bytes().to_vec();fdg.extend_from_slice(&(notes_spid+1).to_le_bytes());
        let mut dg=rec(0,notes_dgid as u16,0xF008,&fdg);rh(&mut dg,15,0,0xF003,&tree);
        let drawing=rec(15,0,0xF002,&dg);
        let mut atom=(256+i as u32).to_le_bytes().to_vec();atom.extend_from_slice(&[0;4]);
        let mut note=rec(0,0,0x03F1,&atom);rh(&mut note,15,0,0x040C,&drawing);
        notes_pages.push(rec(15,0,0x03F0,&note));next_cluster=drawing_clusters(notes_dgid,notes_spid,2,&mut idcls);spid_max=spid_max.max(notes_spid+2);total_shapes+=2;
    }
    // Document container: document atom with our size, the drawing group with
    // our drawings' clusters, and a slide list before EndDocument.
    let mut dbody = vec![];
    for r in records(&src, dc.start, dc.end) {
        let raw = &src[r.start - 8..r.end];
        match r.ty {
            0x03E9 => {
                let mut a = src[r.start..r.end].to_vec();
                let (w, h) = ((p.size.0 as f64 / EMU_PER_MU) as u32, (p.size.1 as f64 / EMU_PER_MU) as u32);
                a[0..4].copy_from_slice(&w.to_le_bytes());
                a[4..8].copy_from_slice(&h.to_le_bytes());
                if (w, h) != (5760, 4320) {
                    a[34..36].copy_from_slice(&6u16.to_le_bytes());
                }
                rh(&mut dbody, r.ver, r.inst, r.ty, &a);
            }
            0x040B => {
                let mut dgg_body = vec![];
                let dgg = child(&src, &r, 0xF000).expect("dgg container");
                for c in records(&src, dgg.start, dgg.end) {
                    if c.ty == 0xF006 {
                        let ids=idcls.clone();
                        let mut nf = vec![];
                        nf.extend_from_slice(&spid_max.to_le_bytes());
                        nf.extend_from_slice(&(ids.len() as u32 + 1).to_le_bytes());
                        nf.extend_from_slice(&total_shapes.to_le_bytes());
                        nf.extend_from_slice(&(master_count+n*2).to_le_bytes());
                        for (d, c2) in ids {
                            nf.extend_from_slice(&d.to_le_bytes());
                            nf.extend_from_slice(&c2.to_le_bytes());
                        }
                        rh(&mut dgg_body, c.ver, c.inst, c.ty, &nf);
                    } else if c.ty!=0xF001 {
                        dgg_body.extend_from_slice(&src[c.start - 8..c.end]);
                    }
                }
                dgg_body.extend_from_slice(&pictures.store);
                let mut inner = vec![];
                rh(&mut inner, 0xF, 0, 0xF000, &dgg_body);
                rh(&mut dbody, r.ver, r.inst, r.ty, &inner);
            }
            0x0FF0 if matches!(r.inst,0|1|2|6) => {}
            0x03EA => {
                let mut master_list=vec![];for (i,m) in masters.parts.iter().enumerate() {let mut a=(2+i as u32).to_le_bytes().to_vec();a.extend([0;8]);a.extend(m.id.to_le_bytes());a.extend([0;4]);rh(&mut master_list,0,0,0x03F3,&a);}rh(&mut dbody,15,1,0x0FF0,&master_list);
                let mut list = vec![];
                for i in 0..n {
                    let mut a = (slide_pid + i).to_le_bytes().to_vec();
                    a.extend_from_slice(&0u32.to_le_bytes());
                    a.extend_from_slice(&0i32.to_le_bytes());
                    a.extend_from_slice(&(256 + i).to_le_bytes());
                    a.extend_from_slice(&0u32.to_le_bytes());
                    rh(&mut list, 0, 0, 0x03F3, &a);
                }
                rh(&mut dbody, 0xF, 0, 0x0FF0, &list);
                if n > 0 {
                    let mut notes = vec![];
                    for i in 0..n {
                        let mut a=(slide_pid+n+i).to_le_bytes().to_vec();a.extend_from_slice(&[0;8]);a.extend_from_slice(&(256+n+i).to_le_bytes());a.extend_from_slice(&[0;4]);
                        rh(&mut notes,0,0,0x03F3,&a);
                    }
                    rh(&mut dbody, 0xF, 2, 0x0FF0, &notes);
                }
                dbody.extend_from_slice(raw);
            }
            _ => dbody.extend_from_slice(raw),
        }
    }
    let mut stream = rec(0xF, 0, 0x03E8, &dbody);
    let mut offsets = vec![0u32];
    for s in master_bytes.iter().chain(&slides).chain(&notes_pages) {
        offsets.push(stream.len() as u32);
        stream.extend_from_slice(s);
    }
    let dir_at = stream.len() as u32;
    let mut dir = (1u32 | ((offsets.len() as u32) << 20)).to_le_bytes().to_vec();
    offsets.iter().for_each(|o| dir.extend_from_slice(&o.to_le_bytes()));
    rh(&mut stream, 0, 0, 0x1772, &dir);
    let edit_at = stream.len() as u32;
    let old_edit = top.iter().find(|r| r.ty == 0x0FF5).expect("user edit");
    let mut ue = src[old_edit.start..old_edit.end].to_vec();
    ue[0..4].copy_from_slice(&(if n > 0 { 256u32 } else { 0 }).to_le_bytes());
    ue[8..12].copy_from_slice(&0u32.to_le_bytes());
    ue[12..16].copy_from_slice(&dir_at.to_le_bytes());
    ue[16..20].copy_from_slice(&1u32.to_le_bytes());
    ue[20..24].copy_from_slice(&(offsets.len() as u32+1).to_le_bytes());
    rh(&mut stream, old_edit.ver, old_edit.inst, 0x0FF5, &ue);
    let mut cur = cu.clone();
    cur[16..20].copy_from_slice(&edit_at.to_le_bytes());
    let mut c = cfb::CompoundFile::create_with_version(cfb::Version::V3, std::io::Cursor::new(vec![])).expect("cfb");
    let mut put = |name: &str, data: &[u8]| {
        if let Ok(mut s) = c.create_stream(name) {
            let _ = s.write_all(data);
        }
    };
    put("/PowerPoint Document", &stream);
    put("/Current User", &cur);
    if !pictures.pictures.is_empty() {put("/Pictures",&pictures.pictures);}
    for name in ["\u{5}SummaryInformation", "\u{5}DocumentSummaryInformation"] {
        if let Some(s) = base.stream(name) {
            put(&format!("/{name}"), &s);
        }
    }
    let _ = c.flush();
    c.into_inner().into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_ppt() {
        let mut p = Presentation::new();
        let t = &mut p.slides[0].shapes[0];
        t.text = Some(TextBody { paras: vec![Para { runs: vec![Run { text: "年度总结".into(), size: Some(40.), bold: true, ..Default::default() }], align: Align::Center, def_size: 40., ..Default::default() }], scale: 1., ..Default::default() });
        let at = p.add_slide(None, None);
        let mut b = Shape::new(9, "Box", "ellipse", (914400, 914400, 1828800, 914400));
        b.fill = Some(0x2B6CD8);
        b.text = Some(TextBody { paras: vec![Para { runs: vec![Run { text: "第一点".into(), ..Default::default() }], def_size: 18., ..Default::default() }, Para { runs: vec![Run { text: "Second".into(), italic: true, ..Default::default() }], def_size: 18., ..Default::default() }], scale: 1., ..Default::default() });
        p.slides[at].shapes.push(b);
        let bytes = export(&p);
        assert_eq!(pureoffice_opc::sniff(&bytes, "ppt"), pureoffice_opc::FileKind::Ppt);
        if let Some(path) = std::env::var_os("PUREOFFICE_DUMP_PPT") {
            std::fs::write(path, &bytes).unwrap();
        }
        let q = import(&bytes).unwrap();
        assert_eq!(q.slides.len(), 2);
        assert_eq!(q.size, (12192000, 6858000));
        let title = q.slides[0].shapes.iter().find_map(|s| s.text.as_ref()).unwrap();
        assert_eq!(title.plain(), "年度总结");
        assert_eq!(title.paras[0].align, Align::Center);
        assert!(title.paras[0].runs[0].bold);
        let ell = q.slides[1].shapes.iter().find(|s| s.geom == "ellipse").unwrap();
        assert_eq!(ell.fill, Some(0x2B6CD8));
        assert_eq!((ell.x / 1000, ell.w / 1000), (914, 1828));
        let tb = ell.text.as_ref().unwrap();
        assert_eq!(tb.plain(), "第一点\nSecond");
        assert!(tb.paras[1].runs[0].italic);
    }

    #[test]
    fn ppt_keeps_presets_rotation_flips_and_arrows() {
        let mut p = Presentation::new();
        let mut star = Shape::new(20, "Star", "star5", (914400, 914400, 914400, 914400));
        star.fill = Some(0xFFC000);
        star.rot = 30.;
        star.flip_h = true;
        let mut ln = Shape::new(21, "Arrow", "line", (0, 0, 1828800, 0));
        ln.line = Some((0xC00000, 2.25));
        ln.arrow = true;
        p.slides[0].shapes.extend([star, ln]);
        let q = import(&export(&p)).unwrap();
        let s = q.slides[0].shapes.iter().find(|s| s.geom == "star5").unwrap();
        assert_eq!((s.rot.round(), s.flip_h, s.fill), (30., true, Some(0xFFC000)));
        let l = q.slides[0].shapes.iter().find(|s| s.geom == "line").unwrap();
        assert!(l.arrow);
        assert_eq!(l.line.map(|x| (x.0, (x.1 * 100.).round())), Some((0xC00000, 225.)));
    }
}
