//! task-30 脚注/尾注: `InlineKind::Note` runs — marker numbering in document
//! order (the paint mirrors it, like `equations::eq_numbers`), the page rail
//! below the content, and the caret probes double-click edit uses.

use crate::editor::core::Pos;
use crate::model::{Block, BlockId, BlockKind, Document, InlineKind, RichText};

/// Notes inside `rt`: (byte offset of the U+FFFC, end?, body text).
pub fn note_spans(rt: &RichText) -> Vec<(usize, bool, String)> {
    let mut out = vec![];
    for (r, m) in rt.spans() {
        let Some(obj) = m.inline.as_ref() else { continue };
        if let InlineKind::Note(n) = &obj.kind {
            for (i, _) in rt.text[r.clone()].char_indices().filter(|(_,c)|*c=='\u{fffc}') {
                out.push((r.start + i, n.end, n.body.text.clone()));
            }
        }
    }
    out
}

/// First footnote number (footnote refs only, endnotes stay document-order
/// markers with a roman label) per block — paint numbers markers and the
/// rail rows from the same walk `eq_numbers` uses.
pub fn note_numbers(doc: &Document) -> rustc_hash::FxHashMap<BlockId, u32> {
    fn walk(blocks: &[Block], map: &mut rustc_hash::FxHashMap<BlockId, u32>, n: &mut u32) {
        for b in blocks {
            let foot = note_spans(&b.text).into_iter().filter(|(_, end, _)| !*end).count() as u32;
            if foot > 0 {
                map.insert(b.id, *n);
                *n += foot;
            }
            if let crate::model::BlockKind::Table(t) = &b.kind {
                for row in &t.rows {
                    for cell in row {
                        walk(&cell.blocks, map, n);
                    }
                }
            }
            walk(&b.children, map, n);
        }
    }
    let mut map = rustc_hash::FxHashMap::default();
    walk(&doc.blocks, &mut map, &mut 1);
    map
}

/// The marker's label: footnotes number from 1, endnotes use a dagger (their
/// real numbering is document-order too, but Word shows them lower-roman —
/// kept simple here).
pub fn label(end: bool, foot_no: u32) -> String {
    if end { "†".into() } else { foot_no.to_string() }
}

/// Replace references only after slicing a laid-out line: original byte offsets stay valid.
pub fn display_text(rt: &RichText, mut foot_no: u32) -> RichText {
    let mut out=RichText::default();
    for (r,m) in rt.spans() {
        let Some(InlineKind::Note(n))=m.inline.as_ref().map(|i|&i.kind) else {out.push(&rt.text[r],m.clone());continue;};
        let mut marks=m.clone();marks.inline=None;
        for c in rt.text[r].chars() {
            if c=='\u{fffc}' {out.push(&label(n.end,foot_no),marks.clone());if !n.end {foot_no+=1;}}
            else {out.push(&c.to_string(),marks.clone());}
        }
    }
    out
}

pub fn style() -> super::layout::RunStyle {
    super::layout::RunStyle {size:10.5,line:14.,before:0.,after:0.,indent:0.,bold:false,mono:false,strike:false,ink:None}
}

#[derive(Clone,Debug)]
pub struct NoteLine {
    pub pos: Pos,
    pub text: RichText,
    pub y: f32,
    pub h: f32,
}

#[derive(Clone, Debug)]
pub struct Endnote {
    pub pos: Pos,
    pub text: RichText,
}

struct Note {
    pos: Pos,
    end: bool,
    body: RichText,
    lines: Vec<NoteLine>,
    height: f32,
}

pub const GAP: f32=12.;

pub struct Flow {
    notes: Vec<Note>,
    by_block: rustc_hash::FxHashMap<BlockId,Vec<usize>>,
    seen: rustc_hash::FxHashSet<usize>,
    ends: Vec<Endnote>,
}

impl Flow {
    pub fn new_with_numbers(doc: &Document,width: f32,measure: super::layout::Measure,numbers: &rustc_hash::FxHashMap<BlockId,u32>) -> Self {
        let mut flow=Self {notes:vec![],by_block:Default::default(),seen:Default::default(),ends:vec![]};
        let style=style();
        doc.for_each_block(|b| {
            let mut number=numbers.get(&b.id).copied().unwrap_or(1);
            for (r,m) in b.text.spans() {
                let Some(InlineKind::Note(n))=m.inline.as_ref().map(|i|&i.kind) else {continue;};
                for (off,_) in b.text.text[r.clone()].char_indices().filter(|(_,c)|*c=='\u{fffc}') {
                    let pos=Pos::new(b.id,r.start+off);
                    let mut body=RichText::plain(format!("{} ",label(n.end,number)));if !n.end {number+=1;}
                    if n.body.is_empty() {body.push("…",Default::default());} else {body.append(&n.body);}
                    let block=Block::new(crate::model::BlockKind::Text,body);
                    let lines:Vec<_>=if n.end {vec![]} else {measure(&block,&style,width).into_iter().map(|line|NoteLine {pos,text:block.text.slice(line.start..line.end),y:0.,h:line.h_or(style.line)}).collect()};
                    let height=lines.iter().map(|l|l.h).sum();
                    flow.by_block.entry(b.id).or_default().push(flow.notes.len());
                    flow.notes.push(Note {pos,end:n.end,body:block.text,lines,height});
                }
            }
        });
        flow
    }

    pub fn refs(&self,id: BlockId,range: std::ops::Range<usize>) -> Vec<usize> {
        self.by_block.get(&id).into_iter().flatten().copied().filter(|i|!self.seen.contains(i)&&range.contains(&self.notes[*i].pos.offset)).collect()
    }

    pub fn atomic_refs(&self,b: &Block) -> Vec<usize> {
        let mut refs=self.refs(b.id,0..usize::MAX);
        if let crate::model::BlockKind::Table(t)=&b.kind {
            for row in &t.rows {for cell in row {if !cell.is_covered() {for child in &cell.blocks {refs.extend(self.atomic_refs(child));}}}}
        }
        for child in &b.children {refs.extend(self.atomic_refs(child));}
        refs
    }

    pub fn height(&self,refs: &[usize]) -> f32 {
        refs.iter().filter(|i|!self.notes[**i].end).map(|i|self.notes[*i].height).sum()
    }

    pub fn first_height(&self,refs: &[usize]) -> f32 {
        refs.iter().find(|i|!self.notes[**i].end).and_then(|i|self.notes[*i].lines.first()).map_or(0.,|l|l.h)
    }

    pub fn accept(&mut self,refs: &[usize],page: &mut super::layout::Page) {
        for &i in refs {if self.seen.insert(i) {
            if self.notes[i].end {self.ends.push(Endnote {pos:self.notes[i].pos,text:self.notes[i].body.clone()});} else {page.notes.extend(self.notes[i].lines.clone());}
        }}
    }

    pub fn take_endnotes(self) -> Vec<Endnote> {
        self.ends
    }
}

pub fn height(page: &super::layout::Page) -> f32 {
    if page.notes.is_empty() {0.} else {GAP+page.notes.iter().map(|l|l.h).sum::<f32>()}
}

pub fn finish_page(pages: &mut Vec<super::layout::Page>,mut page: super::layout::Page) {
    let height=page.content_h;
    let setup=page.setup.clone();
    let content_w=page.content_w;
    let mut remaining:std::collections::VecDeque<_>=std::mem::take(&mut page.notes).into();
    let mut used=0.;let available=(height-page.used-GAP).max(0.);
    while remaining.front().is_some_and(|l|used+l.h<=available+0.01) {
        let line=remaining.pop_front().unwrap();used+=line.h;page.notes.push(line);
    }
    let mut y=height-used;
    for line in &mut page.notes {line.y=y;y+=line.h;}
    pages.push(page);
    continuation_pages(pages,remaining,height,"脚注（续） / Footnotes continued",setup,content_w);
}

fn continuation_pages(pages: &mut Vec<super::layout::Page>,mut lines: std::collections::VecDeque<NoteLine>,height: f32,title: &'static str,setup: crate::page::PageSetup,content_w: f32) {
    while !lines.is_empty() {
        let mut page=super::layout::Page {note_title:Some(title),setup:setup.clone(),content_w,content_h:height,..Default::default()};let mut y=24.;
        while lines.front().is_some_and(|l|y+l.h<=height+0.01)||page.notes.is_empty() {
            let Some(mut line)=lines.pop_front() else {break;};
            line.y=y;y+=line.h;page.notes.push(line);
        }
        pages.push(page);
    }
}

pub fn remeasure_endnotes(notes: Vec<Endnote>, width: f32, measure: super::layout::Measure) -> Vec<NoteLine> {
    let style = style();
    notes.into_iter().flat_map(|note| {
        let block = Block::new(BlockKind::Text, note.text);
        let pos = note.pos;
        measure(&block, &style, width).into_iter().map(move |line| NoteLine {
            pos, text: block.text.slice(line.start..line.end), y: 0., h: line.h_or(style.line),
        })
    }).collect()
}

pub fn append_endnotes(pages: &mut Vec<super::layout::Page>,lines: Vec<NoteLine>,setup: &crate::page::PageSetup) {
    continuation_pages(pages,lines.into(),setup.content_h(),"尾注 / Endnotes",setup.clone(),setup.content_w());
}

/// The note at/around `pos` for double-click editing — same lenient range as
/// `eq_source_at` (a click on the byte after the U+FFFC still counts).
pub fn note_at(core: &crate::editor::core::Core, pos: Pos) -> Option<(Pos, crate::model::NoteBody)> {
    let t = core.text_of(pos.block)?;
    for (ix, _, _) in note_spans(t) {
        if pos.offset >= ix && pos.offset <= ix + crate::editor::core::EQUATION.len() {
            return core.note_at(Pos::new(pos.block, ix)).map(|n| (Pos::new(pos.block, ix), n));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Marks,NoteBody};

    #[test]
    fn long_notes_continue_once_and_endnotes_follow_the_document() {
        let mut block=Block::text("ANCHOR ");
        let add=|b:&mut Block,end,body|b.text.push("\u{fffc}",Marks {inline:Some(crate::docxml::to_inline(InlineKind::Note(NoteBody {end,body:RichText::plain(body)}))),..Default::default()});
        add(&mut block,true,"END FIRST".to_string());
        let at=block.text.len();
        add(&mut block,false,(0..150).map(|i|format!("ROW{i:03}")).collect::<Vec<_>>().join("\n"));
        block.text.push(&format!("\n{}", "paragraph ".repeat(800)),Marks::default());
        add(&mut block,false,"LAST BODY".to_string());add(&mut block,true,"END LAST".to_string());
        let doc=Document {blocks:vec![Block::text(""),block],..Default::default()};
        let pages=super::super::layout::paginate(&doc,&crate::page::PageSetup::default(),&mut |b,s,w|super::super::layout::para_lines(&b.text.text,s,w));
        let rows:Vec<_>=pages.pages.iter().flat_map(|p|&p.notes).collect();
        assert_eq!(rows.len(),153);
        for i in 0..150 {assert_eq!(rows.iter().filter(|l|l.text.text.contains(&format!("ROW{i:03}"))).count(),1);}
        assert_eq!(rows.iter().filter(|l|l.text.text.contains("LAST BODY")).count(),1);
        assert_eq!(pages.pages.last().unwrap().note_title,Some("尾注 / Endnotes"));
        assert!(pages.pages.iter().any(|p|p.note_title==Some("脚注（续） / Footnotes continued")));
        let anchor=pages.pages.iter().position(|p|p.bands.iter().flat_map(|b|&b.placements).any(|p|p.id==doc.blocks[1].id&&p.lines.iter().any(|l|(l.start..l.end).contains(&at)))).unwrap();
        assert_eq!(anchor,0,"an oversized note starts beside its anchor, not after a blank page");
        assert!(pages.pages[anchor].notes.iter().any(|l|l.pos.offset==at));
        for page in &pages.pages {
            if page.note_title.is_none() {assert!(page.notes.iter().all(|l|l.y>=page.used+GAP-0.01));}
            assert!(page.notes.iter().all(|l|l.y+l.h<=pages.content_h+0.01));
            assert!(page.notes.windows(2).all(|w|w[0].y+w[0].h<=w[1].y+0.01));
        }
    }

    #[test]
    fn endnotes_are_remeasured_at_the_final_section_width() {
        let body_text = format!("{}\nSECOND-PARAGRAPH", "narrow-final-section ".repeat(90));
        let mut anchor = Block::text("anchor ");
        anchor.text.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(InlineKind::Note(NoteBody {
            end: true, body: RichText::plain(body_text),
        }))), ..Default::default() });
        let mut wide = crate::page::PageSetup::default();
        wide.custom_paper_mm = Some((300., 297.));
        let mut narrow = crate::page::PageSetup::default();
        narrow.custom_paper_mm = Some((90., 150.));
        let doc = Document { blocks: vec![anchor,
            Block::new(crate::model::BlockKind::Section { setup: Box::new(wide), raw: String::new(), source_hf_refs: None }, RichText::default()),
            Block::text("final section"),
        ], ..Default::default() };
        let pages = super::super::layout::paginate(&doc, &narrow, &mut |b,s,w| super::super::layout::para_lines(&b.text.text,s,w));
        let lines: Vec<_> = pages.pages.iter().filter(|p| p.note_title == Some("尾注 / Endnotes")).flat_map(|p| &p.notes).collect();
        assert!(lines.len() > 10, "endnote lines should wrap at the narrow final width");
        assert!(lines.iter().all(|line| line.h > 0.));
        assert!(lines.iter().any(|line| line.text.text == "SECOND-PARAGRAPH"), "explicit paragraph breaks must survive remeasurement");
    }
}
