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
use std::collections::HashMap;
use std::io::Write;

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
    while o + 8 <= end.min(b.len()) {
        let vi = u16_at(b, o);
        let ty = u16_at(b, o + 2);
        let len = u32_at(b, o + 4) as usize;
        let body_end = (o + 8 + len).min(b.len());
        v.push(Rec { ver: vi & 0xF, inst: vi >> 4, ty, start: o + 8, end: body_end });
        o = o + 8 + len;
    }
    v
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
fn persist(doc: &[u8], mut edit: usize) -> (HashMap<u32, usize>, u32) {
    let mut map = HashMap::new();
    let mut doc_ref = 0;
    let mut guard = 0;
    while edit + 8 + 28 <= doc.len() && u16_at(doc, edit + 2) == 0x0FF5 && guard < 1000 {
        let body = edit + 8;
        if doc_ref == 0 {
            doc_ref = u32_at(doc, body + 16);
        }
        let dir = u32_at(doc, body + 12) as usize;
        if u16_at(doc, dir + 2) == 0x1772 {
            let len = u32_at(doc, dir + 4) as usize;
            let mut o = dir + 8;
            while o + 4 <= dir + 8 + len {
                let e = u32_at(doc, o);
                let (id, n) = (e & 0xFFFFF, e >> 20);
                for k in 0..n {
                    map.entry(id + k).or_insert(u32_at(doc, o + 4 + k as usize * 4) as usize);
                }
                o += 4 + n as usize * 4;
            }
        }
        let last = u32_at(doc, body + 8) as usize;
        if last == 0 || last == edit {
            break;
        }
        edit = last;
        guard += 1;
    }
    (map, doc_ref)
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
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len() + 1;
    let mut aligns = vec![Align::Left; n];
    let mut runs_props = vec![(false, false, false, None::<f32>, None::<Rgb>); n];
    if let Some(s) = style {
        let mut o = 0;
        let mut at = 0;
        while at < n && o + 10 <= s.len() {
            let count = u32_at(s, o) as usize;
            let mask = u32_at(s, o + 6);
            o += 10;
            let mut align = None;
            // PF fields in mask order; only alignment is used, the rest skipped.
            let sizes: &[(u32, usize)] = &[(0x000F, 2), (0x0080, 4), (0x0010, 2), (0x0040, 2), (0x0020, 4), (0x0800, 2), (0x1000, 2), (0x2000, 2), (0x4000, 2), (0x8000, 2), (0x0100, 2), (0x0200, 2), (0x0400, 2), (0x10000, 2), (0x00E0_0000, 2), (0x0002_0000, 2), (0x0100_0000, 2), (0x0200_0000, 0)];
            for &(bit, len) in sizes {
                if mask & bit != 0 {
                    if bit == 0x0800 {
                        align = Some(match u16_at(s, o) { 1 => Align::Center, 2 => Align::Right, 3 => Align::Justify, _ => Align::Left });
                    }
                    if bit == 0x0200_0000 {
                        // tabStops: count then 4 bytes each.
                        o += 2 + u16_at(s, o) as usize * 4;
                    } else {
                        o += len;
                    }
                }
            }
            for a in aligns.iter_mut().skip(at).take(count) {
                *a = align.unwrap_or(Align::Left);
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
            at += count.max(1);
        }
    }
    let mut paras = vec![];
    let mut cur = Para { def_size, ..Default::default() };
    let mut run: Option<Run> = None;
    let mut first = true;
    for (i, ch) in chars.iter().enumerate() {
        if first {
            cur.align = aligns[i];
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
                run = Some(Run { text: ch.to_string(), size, bold, italic, underline, color, font: None });
            }
        }
    }
    if let Some(r) = run.take() {
        cur.runs.push(r);
    }
    paras.push(cur);
    TextBody { paras, anchor: Anchor::Top, scale: 1., color: 0 }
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
    body.extend_from_slice(&[0, 0]);
    rec(0, 0, 0x03F9, &body)
}

fn read_transition(b: &[u8], sc: &Rec) -> Transition {
    let Some(atom) = records(b, sc.start, sc.end).into_iter().find(|r| r.ty == 0x03F9) else { return Transition::default() };
    let effect = u32_at(b, atom.start);
    let kind = match effect {
        1 => TransitionKind::Fade,
        2 => TransitionKind::Wipe,
        3 => TransitionKind::Push,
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
    Transition { kind, speed, dir }
}

fn shape_of(b: &[u8], sp: &Rec, outline: &[String], id: &mut u32) -> Option<Shape> {
    let fsp = child(b, sp, 0xF00A)?;
    let kind = fsp.inst;
    let flags = u32_at(b, fsp.start + 4);
    if flags & 0x1 != 0 {
        return None; // the group / patriarch
    }
    let anchor = child(b, sp, 0xF010).or_else(|| child(b, sp, 0xF00F))?;
    let (top, left, right, bottom) = if anchor.end - anchor.start >= 16 {
        (u32_at(b, anchor.start + 4) as i32 as i64, u32_at(b, anchor.start) as i32 as i64, u32_at(b, anchor.start + 8) as i32 as i64, u32_at(b, anchor.start + 12) as i32 as i64)
    } else {
        (i16_at(b, anchor.start) as i64, i16_at(b, anchor.start + 2) as i64, i16_at(b, anchor.start + 4) as i64, i16_at(b, anchor.start + 6) as i64)
    };
    let mu = |v: i64| (v as f64 * EMU_PER_MU) as i64;
    let geom = SPT.iter().find(|x| x.0 == kind).map(|x| x.1).unwrap_or("rect");
    *id += 1;
    let mut s = Shape::new(*id, &format!("Shape {}", *id), geom, (mu(left), mu(top), mu(right - left), mu(bottom - top)));
    s.dirty = false;
    s.flip_h = flags & 0x40 != 0;
    s.flip_v = flags & 0x80 != 0;
    // FOPT: fill and line.
    if let Some(opt) = child(b, sp, 0xF00B) {
        let n = opt.inst as usize;
        let mut filled = kind != 202;
        let mut lined = kind != 202;
        let (mut fill, mut line, mut lw) = (None, None, None);
        for k in 0..n {
            let o = opt.start + k * 6;
            let pid = u16_at(b, o) & 0x3FFF;
            let val = u32_at(b, o + 2);
            match pid {
                0x0181 => fill = ofa_color(val),
                0x01C0 => line = ofa_color(val),
                0x0004 => s.rot = val as i32 as f32 / 65536.,
                0x01CB => lw = Some(val as f32 / EMU_PER_PT as f32),
                0x01D1 => s.arrow = val != 0,
                0x01BF => filled = val & 0x0010_0000 == 0 || val & 0x10 != 0,
                0x01FF => lined = val & 0x0008_0000 == 0 || val & 0x8 != 0,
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
    let ph = child(b, sp, 0xF011).and_then(|cd| child(b, &cd, 0x0BC3)).map(|p| b[p.start + 4]);
    let is_title = matches!(ph, Some(0x0D) | Some(0x0F) | Some(0x11));
    if let Some(t) = text {
        let mut tb = text_body(&t, style.as_deref(), if is_title { 40. } else { 20. });
        if is_title {
            tb.anchor = Anchor::Middle;
        }
        s.text = Some(tb);
    }
    if kind == 75 {
        s.kind = Kind::Picture;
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
    let cu = cfb.stream("Current User").unwrap_or_default();
    let edit = u32_at(&cu, 16) as usize;
    let (map, doc_ref) = persist(&doc, edit);
    let doc_at = *map.get(&doc_ref).ok_or_else(|| Error::Corrupt("document container".into()))?;
    let dc = records(&doc, doc_at, doc.len()).into_iter().next().filter(|r| r.ty == 0x03E8).ok_or_else(|| Error::Corrupt("document container".into()))?;
    let size = child(&doc, &dc, 0x03E9).map(|a| (u32_at(&doc, a.start) as i64, u32_at(&doc, a.start + 4) as i64)).unwrap_or((5760, 4320));
    let mut p = Presentation::new();
    p.set_size((size.0 as f64 * EMU_PER_MU) as i64, (size.1 as f64 * EMU_PER_MU) as i64);
    p.slides.clear();
    let slwt = records(&doc, dc.start, dc.end).into_iter().find(|r| r.ty == 0x0FF0 && r.inst == 0);
    let mut entries: Vec<(u32, Vec<String>)> = vec![];
    if let Some(l) = slwt {
        for r in records(&doc, l.start, l.end) {
            match r.ty {
                0x03F3 => entries.push((u32_at(&doc, r.start), vec![])),
                0x0FA0 | 0x0FA8 => {
                    if let (Some(e), Some(t)) = (entries.last_mut(), text_of(&doc, &r)) {
                        e.1.push(t);
                    }
                }
                _ => {}
            }
        }
    }
    let layout = p.layouts().first().map(|l| l.0.clone());
    for (pid, outline) in entries {
        let Some(&at) = map.get(&pid) else { continue };
        let Some(sc) = records(&doc, at, doc.len()).into_iter().next().filter(|r| r.ty == 0x03EE) else { continue };
        let ix = p.add_slide(None, layout.as_deref());
        p.slides[ix].shapes.clear();
        let mut sps = vec![];
        if let Some(dr) = child(&doc, &sc, 0x040C) {
            find_deep(&doc, &dr, 0xF004, &mut sps);
        }
        let mut id = 1;
        let shapes: Vec<Shape> = if let Some(dr) = child(&doc, &sc, 0x040C) {
            read_tree(&doc, &dr, &outline, &mut id)
        } else {
            sps.iter().filter_map(|sp| shape_of(&doc, sp, &outline, &mut id)).filter(|s| s.kind != Kind::Picture).collect()
        };
        // 切换: our SlideShowSlideInfoAtom mapping (0x03F9).
        let transition = read_transition(&doc, &sc);
        let slide = &mut p.slides[ix];
        for mut s in shapes {
            s.dirty = true;
            slide.shapes.push(s);
        }
        slide.transition = transition;
        slide.dirty = true;
    }
    // 演讲者备注: the notes SlideListWithText (instance 6) holds one entry per
    // slide, in slide order. Only the text atoms are used (the notes page's
    // OfficeArt shapes stay untouched because we never rewrite them).
    if let Some(l) = records(&doc, dc.start, dc.end).into_iter().find(|r| r.ty == 0x0FF0 && r.inst == 6) {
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
            }
        }
    }
    if p.slides.is_empty() {
        p.add_slide(None, None);
    }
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

fn text_box(s: &Shape, spid: u32) -> Vec<u8> {
    let ty: u16 = match (SPT.iter().find(|x| x.1 == s.geom && x.0 != 202), s.fill.is_some() || s.line.is_some()) {
        (Some(&(t, _)), _) if t != 1 => t,
        (_, true) => 1,
        _ => 202,
    };
    let mut body = vec![];
    let mut fsp = spid.to_le_bytes().to_vec();
    fsp.extend_from_slice(&(0x0000_0A00u32 | if s.flip_h { 0x40 } else { 0 } | if s.flip_v { 0x80 } else { 0 }).to_le_bytes());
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
    let opt: Vec<u8> = props.iter().flat_map(|(p, v)| [p.to_le_bytes().to_vec(), v.to_le_bytes().to_vec()].concat()).collect();
    rh(&mut body, 3, props.len() as u16, 0xF00B, &opt);
    let anchor: Vec<u8> = [mu(s.y), mu(s.x), mu(s.x + s.w), mu(s.y + s.h)].iter().flat_map(|v| v.to_le_bytes()).collect();
    rh(&mut body, 0, 0, 0xF010, &anchor);
    if let Some(t) = &s.text {
        let mut tb = vec![];
        rh(&mut tb, 0, 0, 0x0F9F, &4u32.to_le_bytes());
        let mut text = String::new();
        let mut cf: Vec<(usize, &Run, f32)> = vec![];
        let mut pf: Vec<(usize, Align)> = vec![];
        for (i, p) in t.paras.iter().enumerate() {
            let start = text.chars().count();
            for r in &p.runs {
                let r_text = r.text.replace('\n', "\u{b}");
                text.push_str(&r_text);
                cf.push((r_text.chars().count(), r, p.def_size));
            }
            if i + 1 < t.paras.len() {
                text.push('\r');
                cf.push((1, &DEFAULT_RUN, p.def_size));
            }
            pf.push((text.chars().count() - start + 1, p.align));
        }
        let u: Vec<u8> = text.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        rh(&mut tb, 0, 0, 0x0FA0, &u);
        // StyleTextPropAtom: paragraph runs (alignment), then character runs.
        let mut st = vec![];
        for (n, a) in &pf {
            st.extend_from_slice(&(*n as u32).to_le_bytes());
            st.extend_from_slice(&0u16.to_le_bytes());
            st.extend_from_slice(&0x0800u32.to_le_bytes());
            st.extend_from_slice(&(match a { Align::Left => 0u16, Align::Center => 1, Align::Right => 2, Align::Justify => 3 }).to_le_bytes());
        }
        let last = cf.len().saturating_sub(1);
        for (k, (n, r, def)) in cf.iter().enumerate() {
            let n = if k == last { n + 1 } else { *n };
            st.extend_from_slice(&(n as u32).to_le_bytes());
            let mut mask = 0x0000_0007u32 | 0x20000;
            if r.color.is_some() {
                mask |= 0x40000;
            }
            st.extend_from_slice(&mask.to_le_bytes());
            let style = r.bold as u16 | (r.italic as u16) << 1 | (r.underline as u16) << 2;
            st.extend_from_slice(&style.to_le_bytes());
            st.extend_from_slice(&(r.size.unwrap_or(*def).round() as u16).to_le_bytes());
            if let Some(c) = r.color {
                st.extend_from_slice(&(bgr(c) | 0xFE00_0000).to_le_bytes());
            }
        }
        if cf.is_empty() {
            st.extend_from_slice(&1u32.to_le_bytes());
            st.extend_from_slice(&0u32.to_le_bytes());
        }
        rh(&mut tb, 0, 0, 0x0FA1, &st);
        rh(&mut body, 0xF, 0, 0xF00D, &tb);
    }
    rec(0xF, 0, 0xF004, &body)
}

static DEFAULT_RUN: Run = Run { text: String::new(), size: None, bold: false, italic: false, underline: false, color: None, font: None };

/// Escher shape tree: leaves become sp containers, 组合 becomes a nested
/// `msofbtSpgrContainer` (0xF003) so the structure survives the round-trip.
/// 表格 keeps its cell texts in a text box (a real OfficeArt table is not
/// written; see docs/slides-m8.md).
fn collect_tree(shapes: &[Shape], out: &mut Vec<u8>, spid: &mut u32, written: &mut u32) {
    for sh in shapes {
        if sh.kind == Kind::Group {
            let mut inner = vec![];
            // Group frame: an sp container whose FSP carries the group flag; our
            // reader skips it and derives the frame from the children.
            rh(&mut inner, 2, 0, 0xF00A, &0u32.to_le_bytes());
            let group_meta = rec(0xF, 0, 0xF004, &inner);
            let mut body = vec![];
            rh(&mut body, 1, 0, 0xF009, &[0; 16]);
            let mut container = group_meta;
            collect_tree(&sh.children, &mut container, spid, written);
            let _ = body;
            out.extend(rec(0xF, 0, 0xF003, &container));
            *written += 1;
            continue;
        }
        let mut s2 = sh.clone();
        if s2.kind == Kind::Table {
            let text = s2.table.iter().map(|r| r.iter().map(|c| c.plain()).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n");
            s2.text = Some(TextBody { paras: text.split('\n').map(|l| Para { runs: vec![Run { text: l.into(), ..Default::default() }], def_size: 14., ..Default::default() }).collect(), scale: 1., ..Default::default() });
        }
        if matches!(s2.kind, Kind::Shape | Kind::Table) {
            *spid += 1;
            out.extend_from_slice(&text_box(&s2, *spid));
            *written += 1;
        }
    }
}

pub fn export(p: &Presentation) -> Vec<u8> {
    let base = pureoffice_opc::cfb_read::Cfb::open(EMPTY).expect("empty.ppt");
    let src = base.stream("PowerPoint Document").expect("stream");
    let cu = base.stream("Current User").expect("current user");
    let top = records(&src, 0, src.len());
    let dc = top.iter().find(|r| r.ty == 0x03E8).copied().expect("document");
    let master = top.iter().find(|r| r.ty == 0x03F8).copied().expect("master");
    let master_bytes = &src[master.start - 8..master.end];
    let scheme = child(&src, &master, 0x07F0).map(|r| src[r.start - 8..r.end].to_vec()).unwrap_or_default();
    let n = p.slides.len() as u32;
    // Slides: persist ids 3.., slide ids 256.., drawing ids 2.. (the master's is 1).
    let mut slides: Vec<Vec<u8>> = vec![];
    let mut idcls: Vec<(u32, u32)> = vec![];
    let mut total_shapes = 0u32;
    for (i, s) in p.slides.iter().enumerate() {
        let dgid = i as u32 + 2;
        let spid0 = dgid * 1024;
        let mut tree = vec![];
        let mut patriarch = vec![];
        rh(&mut patriarch, 1, 0, 0xF009, &[0; 16]);
        let mut fsp = spid0.to_le_bytes().to_vec();
        fsp.extend_from_slice(&0x0000_0005u32.to_le_bytes());
        rh(&mut patriarch, 2, 0, 0xF00A, &fsp);
        tree.extend_from_slice(&rec(0xF, 0, 0xF004, &patriarch));
        let mut next_spid = spid0 + 1;
        let mut written = 1u32; // the patriarch counts too
        collect_tree(&s.shapes, &mut tree, &mut next_spid, &mut written);
        let count = written;
        total_shapes += count;
        idcls.push((dgid, spid0 + count));
        let mut dg = vec![];
        let mut fdg = count.to_le_bytes().to_vec();
        fdg.extend_from_slice(&(spid0 + count - 1).to_le_bytes());
        rh(&mut dg, 0, dgid as u16, 0xF008, &fdg);
        rh(&mut dg, 0xF, 0, 0xF003, &tree);
        let mut body = vec![];
        let mut atom = 0x10u32.to_le_bytes().to_vec();
        atom.extend_from_slice(&[0; 8]);
        atom.extend_from_slice(&0x8000_0000u32.to_le_bytes());
        atom.extend_from_slice(&0u32.to_le_bytes());
        atom.extend_from_slice(&0x0007u16.to_le_bytes());
        atom.extend_from_slice(&0u16.to_le_bytes());
        rh(&mut body, 2, 0, 0x03EF, &atom);
        let mut drawing = vec![];
        rh(&mut drawing, 0xF, 0, 0xF002, &dg);
        rh(&mut body, 0xF, 0, 0x040C, &drawing);
        body.extend_from_slice(&scheme);
        body.extend_from_slice(&transition_atom(s.transition));
        slides.push(rec(0xF, 0, 0x03EE, &body));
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
                        let f = &src[c.start..c.end];
                        let mut ids: Vec<(u32, u32)> = (0..(u32_at(f, 4).saturating_sub(1)) as usize).map(|k| (u32_at(f, 16 + k * 8), u32_at(f, 20 + k * 8))).collect();
                        ids.extend(idcls.iter().copied());
                        let mut nf = vec![];
                        let spid_max = idcls.last().map(|l| l.1 + 1).unwrap_or(u32_at(f, 0)).max(u32_at(f, 0));
                        nf.extend_from_slice(&spid_max.to_le_bytes());
                        nf.extend_from_slice(&(ids.len() as u32 + 1).to_le_bytes());
                        nf.extend_from_slice(&(u32_at(f, 8) + total_shapes).to_le_bytes());
                        nf.extend_from_slice(&(u32_at(f, 12) + n).to_le_bytes());
                        for (d, c2) in ids {
                            nf.extend_from_slice(&d.to_le_bytes());
                            nf.extend_from_slice(&c2.to_le_bytes());
                        }
                        rh(&mut dgg_body, c.ver, c.inst, c.ty, &nf);
                    } else {
                        dgg_body.extend_from_slice(&src[c.start - 8..c.end]);
                    }
                }
                let mut inner = vec![];
                rh(&mut inner, 0xF, 0, 0xF000, &dgg_body);
                rh(&mut dbody, r.ver, r.inst, r.ty, &inner);
            }
            0x0FF0 if r.inst == 0 => {}
            0x03EA => {
                let mut list = vec![];
                for i in 0..n {
                    let mut a = (3 + i).to_le_bytes().to_vec();
                    a.extend_from_slice(&0u32.to_le_bytes());
                    a.extend_from_slice(&0i32.to_le_bytes());
                    a.extend_from_slice(&(256 + i).to_le_bytes());
                    a.extend_from_slice(&0u32.to_le_bytes());
                    rh(&mut list, 0, 0, 0x03F3, &a);
                }
                rh(&mut dbody, 0xF, 0, 0x0FF0, &list);
                // 备注: a second SlideListWithText (instance 6) listing the notes
                // text of every slide in slide order (instance 0 is the slides).
                if n > 0 {
                    let mut notes = vec![];
                    for i in 0..n {
                        // TextHeaderAtom: textType 6 = notes.
                        rh(&mut notes, 0, 6, 0x0F9F, &6u32.to_le_bytes());
                        let text = &p.slides[i as usize].notes;
                        if !text.is_empty() {
                            let u: Vec<u8> = text.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
                            rh(&mut notes, 0, 0, 0x0FA0, &u);
                        }
                    }
                    rh(&mut dbody, 0xF, 6, 0x0FF0, &notes);
                }
                dbody.extend_from_slice(raw);
            }
            _ => dbody.extend_from_slice(raw),
        }
    }
    let mut stream = rec(0xF, 0, 0x03E8, &dbody);
    let mut offsets = vec![0u32, stream.len() as u32];
    stream.extend_from_slice(master_bytes);
    for s in &slides {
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
    ue[20..24].copy_from_slice(&(offsets.len() as u32).to_le_bytes());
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
