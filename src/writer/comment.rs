//! M2 批注 / 题注: the margin comment strip the feature map (§7.9/7.11) draws
//! beside each page, plus 题注 numbering for images.
//!
//! Data lives on the document (`Document::comments` + `Marks::comment`
//! anchors, written as `<comments>` + `<comment id="…">` in DocxXML), so this
//! file only wires dialogs → model edits → a rail next to the page stack.
//! `render::render_pages` stays untouched: `page_area` mounts the rail beside
//! the sheets and `comment_chip`s position themselves from `layout::Placed`
//! geometry — the "sidebar comment strip" the spec accepts as the in-page
//! marker.

use super::{render, WriterView};
use crate::editor::core::{Core, EditKind, Pos, Selection};
use crate::model::{BlockId, BlockKind, Comment, comment_anchor, each_text_mut};
use crate::theme::{self, Theme};
use gpui::prelude::FluentBuilder;
use gpui::*;

/// Width of the rail + chips; the sheets sit to its left.
const RAIL_W: f32 = 236.;

fn select_comment(core:&mut Core,id:&str) -> bool {
    let Some((block,r))=comment_anchor(&core.doc.blocks,id) else {return false;};
    core.block_sel=None;core.cell_sel=None;
    core.sel=Selection {anchor:Pos::new(block,r.start),head:Pos::new(block,r.end)};
    core.reveal_caret();true
}

fn next_comment(core:&Core,forward:bool) -> Option<String> {
    let mut positions=rustc_hash::FxHashMap::default();
    core.doc.for_each_block(|b| {positions.insert(b.id,positions.len());});
    let mut order:Vec<_>=core.doc.comments.iter().filter_map(|c|comment_anchor(&core.doc.blocks,&c.id).map(|(b,r)|(&c.id,b,r))).collect();
    order.sort_by_key(|(_,b,r)|(positions.get(b).copied().unwrap_or(usize::MAX),r.start));
    if order.is_empty() {return None;}
    let sel=core.sel;
    let current=order.iter().position(|(_,b,r)|sel.anchor==Pos::new(*b,r.start)&&sel.head==Pos::new(*b,r.end))
        .or_else(||order.iter().position(|(_,b,r)|*b==sel.head.block&&r.contains(&sel.head.offset)));
    let next=match (current,forward) {(Some(i),true)=>(i+1)%order.len(),(Some(i),false)=>(i+order.len()-1)%order.len(),(None,true)=>0,(None,false)=>order.len()-1};
    Some(order[next].0.clone())
}

/// The pages a block can be on.
pub(super) fn pages_with(core:&Core,pages:&super::layout::Pages,id:BlockId) -> std::ops::Range<usize> {
    core.top_of(id).map_or(0..pages.len(),|top|pages.with_top(top,core.doc.blocks[top].id))
}

pub(super) fn anchor_location(core:&Core,pages:&super::layout::Pages,pos:Pos) -> Option<(usize,f32)> {
    // How far down in the table the row is, and the line itself, which can be on a later page than its row.
    let mut target=pos.block;let (mut row_y,mut line_y)=(0.,0.);
    loop {
        let mut end=None;
        for i in pages_with(core,pages,target) {for band in &pages.pages[i].bands {for p in &band.placements {
            if p.id!=target {continue;}
            if let Some(part)=p.part {match part.at(line_y) {Some(y)=>return Some((i,p.y+part.at(row_y).unwrap_or(y))),None=>continue}}
            if p.atomic {return Some((i,p.y+row_y));}
            let mut y=p.y;
            for line in &p.lines {
                if pos.offset>=line.start&&pos.offset<line.end {return Some((i,y));}
                if pos.offset==line.end {end=Some((i,y));}
                y+=line.h_or(p.style.line);
            }
        }}}
        if end.is_some() {return end;}
        let (table,row,col)=core.cell_of(target)?;let t=core.table(table)?;
        let top=render::table_row_top(t,row,pages.table_rows.get(&table));
        line_y+=top+pages.in_cell(table,t,(row,col),target,if target==pos.block {pos.offset} else {0});row_y+=top;target=table;
    }
}

impl WriterView {
    /// 新建批注 / ⌥⌘M result: wrap the current selection in a comment anchor
    /// and append the note. `apply_marks` covers a multi-block selection;
    /// `target` already filtered out code blocks.
    pub fn add_comment(&mut self, text: &str, date: &str, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        let id = self.core.next_comment_id();
        let note = Comment::new(id.clone(), crate::settings::text("我"), date, text);
        // `apply_marks` takes a Copy closure; capture a &str.
        let anchor = id.as_str();
        self.core.apply_marks(move |m| m.comment = Some(anchor.to_string()));
        if comment_anchor(&self.core.doc.blocks, &id).is_some() {
            self.core.doc.comments.push(note);
            self.changed(cx);
        }
    }

    /// 编辑 (rail ✎): update the note, keep its anchor.
    pub fn edit_comment(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        if self.core.doc.comments.iter().any(|c| c.id == id) {
            self.core.checkpoint(EditKind::Other);
            let c = self.core.doc.comments.iter_mut().find(|c| c.id == id).unwrap();
            c.text = text.to_string();
            self.changed(cx);
        }
    }

    /// 删除: drop the note and unwrap its anchor (text keeps its other marks).
    pub fn delete_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        let id = id.to_string();
        self.core.checkpoint(EditKind::Other);
        self.core.doc.comments.retain(|c| c.id != id);
        each_text_mut(&mut self.core.doc.blocks, &mut |t| {
            t.update_marks(0..t.len(), |m| {
                if m.comment.as_deref() == Some(id.as_str()) {
                    m.comment = None;
                }
            })
        });
        self.changed(cx);
    }

    /// 解决/重新打开: resolved chips dim and stay listed until 删除.
    pub fn toggle_resolve_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        if self.core.doc.comments.iter().any(|c| c.id == id) {
            self.core.checkpoint(EditKind::Other);
            let c = self.core.doc.comments.iter_mut().find(|c| c.id == id).unwrap();
            c.resolved = !c.resolved;
            self.changed(cx);
        }
    }

    /// Select the anchored text and bring it into view (chip click, 上/下一条).
    fn goto_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        if select_comment(&mut self.core,id) {
            self.comments_visible=true;self.goal_x=None;
            self.autoscroll_pending = true;
            cx.notify();
        }
    }

    /// 上一条 / 下一条 in document order, wrapping at both ends.
    /// (Ribbon `rv-prev`/`rv-next` — wired when office-plan lands them.)
    #[allow(dead_code)]
    pub fn step_comment(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(id)=next_comment(&self.core,forward) {self.goto_comment(&id,cx);}
    }

    /// 视图 ribbon's 批注开关 (`vw-comments`).
    #[allow(dead_code)]
    pub fn toggle_comments(&mut self, cx: &mut Context<Self>) {
        self.comments_visible = !self.comments_visible;
        cx.notify();
    }

    /// Rail 编辑: reopen the 编辑批注 dialog seeded with the note.
    pub fn open_comment_edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.core.doc.comments.iter().find(|c| c.id == id) {
            let (id,text,date)=(c.id.clone(),c.text.clone(),c.date.clone());
            self.dialogs.update(cx,|d,cx|d.open_comment_edit_with_date(id,&text,&date,window,cx));
        }
    }

    /// First image block under the caret/block selection, for 插入题注.
    pub fn selected_image(&self) -> Option<BlockId> {
        let pick = |id: BlockId| match self.core.block(id).map(|b| &b.kind) {
            Some(BlockKind::Image { .. }) => Some(id),
            _ => None,
        };
        for id in self.core.block_sel_ids() {
            if let Some(hit) = pick(id) {
                return Some(hit);
            }
        }
        pick(self.core.sel.head.block)
    }

    /// 题注 result: `图 {n} {text}` on the selected image, n counting images
    /// with a non-empty caption before it (Word's auto-numbered caption).
    pub fn insert_caption(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        let Some(id) = self.selected_image() else { return };
        let mut n = 0usize;
        count_numbered(&self.core.doc.blocks, &mut n, Some(id));
        self.core.checkpoint(EditKind::Other);
        if let Some(b) = self.core.block_mut(id)
            && let BlockKind::Image { caption, .. } = &mut b.kind
        {
            let caption_text = if text.trim().is_empty() {
                format!("{} {}", crate::settings::text("图"), n + 1)
            } else {
                format!("{} {} {}", crate::settings::text("图"), n + 1, text.trim())
            };
            *caption = Some(caption_text);
            self.changed(cx);
        }
    }

    /// The strip rendered beside `render_pages`: one chip per 批注 that still
    /// has an anchor, level with the block it is on. Mounted by `page_area`
    /// (`mod.rs`), inside the same theme::light scope as the sheets.
    pub fn comment_rail(&self, zoom: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.comments_visible || self.core.doc.comments.is_empty() {
            return None;
        }
        let setup = self.page_setup();
        let (_, ph) = setup.size_px();
        let mut chips: Vec<(&Comment, usize, f32)> = vec![];
        let mut facts=self.facts.borrow_mut();
        let anchors=facts.anchors(&self.core.doc.blocks);
        for c in &self.core.doc.comments {
            if let Some(&(block,start))=anchors.get(c.id.as_str())
                && let Some((page,y))=anchor_location(&self.core,&self.pages,Pos::new(block,start))
            {
                chips.push((c, page, y));
            }
        }
        chips.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
        let top=|page:usize,y:f32|22.+page as f32*(ph*zoom+render::PAGE_GAP)+(setup.margins.top+y)*zoom;
        let (_,first_page,first_y)=*chips.first()?;
        let mut rail=div().absolute().right_0().top(px(top(first_page,first_y))).w(px(RAIL_W)).flex().flex_col();
        for (i,(c,page,y)) in chips.iter().enumerate() {
            let gap=chips.get(i+1).map_or(0.,|(_,p,y2)|(top(*p,*y2)-top(*page,*y)).max(0.));
            rail=rail.child(div().w_full().flex_none().min_h(px(gap)).pb(px(8.)).child(self.comment_chip(c,cx)));
        }
        Some(rail.into_any_element())
    }

    fn comment_chip(&self, c: &Comment, cx: &mut Context<Self>) -> impl IntoElement {
        let id = SharedString::from(c.id.clone());
        let (eid, did, rid) = (
            SharedString::from(format!("c-edit-{}", c.id)),
            SharedString::from(format!("c-del-{}", c.id)),
            SharedString::from(format!("c-res-{}", c.id)),
        );
        let (for_edit, for_del, for_res, for_jump) = (c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone());
        div()
            .id(id)
            .relative()
            .mx(px(8.))
            .w(px(RAIL_W - 16.))
            .p(px(8.))
            .rounded(px(6.))
            .bg(white())
            .shadow(theme::shadow_panel())
            .border_1()
            .border_color(Theme::line_border())
            .cursor_pointer()
            .when(c.resolved, |d| d.opacity(0.6))
            .on_click(cx.listener(move |this, _, _, cx| this.goto_comment(&for_jump, cx)))
            .child(
                div().flex().flex_wrap().items_center().gap(px(4.)).text_size(px(10.5)).text_color(Theme::text_caption()).child(
                    div().w(px(6.)).h(px(6.)).rounded_full().flex_none().bg(theme::c(theme::craft::O500)),
                )
                .child(if c.author.is_empty() { crate::settings::tr("未知作者","Unknown author").to_string() } else { c.author.clone() })
                .child(if c.date.is_empty() { String::new() } else { c.date.clone() })
                .when(c.resolved, |d| d.child(crate::settings::text("已解决").to_string())),
            )
            .child(
                div()
                    .mt(px(4.))
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(Theme::text())
                    .child(c.text.clone()),
            )
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .gap(px(8.))
                    .text_size(px(10.5))
                    .text_color(Theme::link())
                    .child(
                        div()
                            .id(eid)
                            .cursor_pointer()
                            .hover(|s| s.text_color(Theme::link_hover()))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_comment_edit(&for_edit, window, cx)))
                            .child(crate::settings::text("编辑").to_string()),
                    )
                    .child(
                        div()
                            .id(rid)
                            .cursor_pointer()
                            .hover(|s| s.text_color(Theme::link_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_resolve_comment(&for_res, cx)))
                            .child(crate::settings::text(if c.resolved { "重新打开" } else { "解决" }).to_string()),
                    )
                    .child(
                        div()
                            .id(did)
                            .cursor_pointer()
                            .hover(|s| s.text_color(Theme::link_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| this.delete_comment(&for_del, cx)))
                            .child(crate::settings::text("删除").to_string()),
                    ),
            )
    }
}

/// Count captioned images in document order, stopping before `before`
/// (`None` counts all): the n of `图 n` the next caption gets.
fn count_numbered(blocks: &[crate::model::Block], n: &mut usize, before: Option<BlockId>) -> bool {
    for b in blocks {
        if Some(b.id) == before {
            return true;
        }
        if let BlockKind::Image { caption, .. } = &b.kind
            && caption.as_deref().is_some_and(|c| !c.is_empty())
        {
            *n += 1;
        }
        if let BlockKind::Table(t) = &b.kind {
            for row in &t.rows {
                for cell in row {
                    if count_numbered(&cell.blocks, n, before) {
                        return true;
                    }
                }
            }
        }
        if count_numbered(&b.children, n, before) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{anchor_location, next_comment, select_comment};
    use crate::editor::core::{Core, Pos, Selection};
    use crate::model::{comment_anchor, Block, BlockKind, Comment, Document, Marks, RichText};

    #[test]
    fn comments_navigate_same_paragraph_and_table_on_later_page() {
        let mut p=Block::text("");let paragraph=p.id;p.text.push("甲",Marks {comment:Some("a".into()),..Default::default()});p.text.push(" ",Marks::default());p.text.push("乙",Marks {comment:Some("b".into()),..Default::default()});
        let mut t=pureoffice_core::legacy::table_block(vec![vec!["首行".into()],vec!["表内锚".into()]]);
        let table=t.id;
        if let BlockKind::Table(t)=&mut t.kind {t.rows[1][0].blocks[0].text.update_marks(0.."表内锚".len(),|m|m.comment=Some("c".into()));}
        let d=Document {blocks:vec![p,Block::new(BlockKind::PageBreak,RichText::default()),t],comments:["c","b","a"].into_iter().map(|id|Comment::new(id,"","",id)).collect(),..Default::default()};
        let mut core=Core::new(d);core.sel=Selection::caret(Pos::new(paragraph,0));
        assert_eq!(next_comment(&core,true).as_deref(),Some("b"));
        assert!(select_comment(&mut core,"b"));assert_eq!(next_comment(&core,true).as_deref(),Some("c"));
        assert!(select_comment(&mut core,"c"));assert_eq!(next_comment(&core,true).as_deref(),Some("a"));assert_eq!(next_comment(&core,false).as_deref(),Some("b"));
        assert_eq!(core.cell_of(core.sel.head.block),Some((table,1,0)));assert!(core.cell_sel.is_none());
        let pages=super::super::layout::paginate(&core.doc,&crate::page::PageSetup::default(),&mut |b,s,w|super::super::layout::para_lines(&b.text.text,s,w));
        let (page,y)=anchor_location(&core,&pages,core.sel.head).unwrap();assert_eq!(page,1);
        let table_y=pages.pages[page].bands.iter().flat_map(|b|&b.placements).find(|p|p.id==table).unwrap().y;
        assert_eq!(y,table_y+26.);
        assert!(select_comment(&mut core,"a"));assert!(core.cell_sel.is_none());assert_eq!(next_comment(&core,true).as_deref(),Some("b"));
    }

    #[test]
    fn comments_on_split_paragraphs_use_the_actual_anchor_page() {
        let mut p=Block::text(&"字".repeat(20000));let end=p.text.len();p.text.update_marks(end-3..end,|m|m.comment=Some("a".into()));
        let core=Core::new(Document {blocks:vec![p],comments:vec![Comment::new("a","","","尾部")],..Default::default()});
        let pages=super::super::layout::paginate(&core.doc,&crate::page::PageSetup::default(),&mut |b,s,w|super::super::layout::para_lines(&b.text.text,s,w));
        let (b,r)=comment_anchor(&core.doc.blocks,"a").unwrap();let (page,_)=anchor_location(&core,&pages,Pos::new(b,r.start)).unwrap();
        assert!(page>0);assert_eq!(page,pages.pages.len()-1);
    }
}
