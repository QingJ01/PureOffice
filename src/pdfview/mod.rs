//! PDF: a reader with continuous pages, a thumbnail rail and zoom. Pages are
//! rasterised on background threads at the screen's pixel density and cached
//! per zoom level; only pages near the viewport are rendered.

use crate::fluent;
use crate::input::{TextField, TextFieldEvent};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use crate::ribbon::{Cmd, Ctl, Ribbon, group, tab};
use crate::save_conflict::{FileFingerprint,SaveTarget};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::Family;
use pureoffice_pdf::{Anno, Char, FormEdit, FormField, FormId, FormKind, FormValue, Hit, PageEdit, Pdf};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

mod annotations;
mod forms;
use annotations::{EditState, Tool};
use pureoffice_pdf::AnnoKind;
use crate::writer::dialogs::{Dialogs, DialogEvent, DialogResult};

const GAP: f32 = 16.;
const THUMB_W: f32 = 120.;
const RAIL_W: f32 = 168.;

/// A selection: anchor and cursor each hold (page, char index). `word` marks
/// double-click selection, which extends whole words while dragging.
#[derive(Clone, Copy)]
struct Sel {
    a: (usize, usize),
    c: (usize, usize),
    word: bool,
}

fn ordered_selection(order:&[usize],s:Sel)->Option<(Sel,usize,usize)> {
    let a=order.iter().position(|&p|p==s.a.0)?;let c=order.iter().position(|&p|p==s.c.0)?;
    Some(if (a,s.a.1)<=(c,s.c.1) {(s,a,c)} else {(Sel {a:s.c,c:s.a,word:s.word},c,a)})
}

fn selection_after(order:&[usize],anchor:(usize,usize),at:(usize,usize))->bool {
    let rank=|p|order.iter().position(|&v|v==p).unwrap_or(usize::MAX);
    (rank(at.0),at.1)>=(rank(anchor.0),anchor.1)
}

fn page_at(pages:impl IntoIterator<Item=(usize,f32,f32)>,at:(f32,f32),scroll:f32,zoom:f32,width:f32)->Option<(usize,f32,f32)> {
    let y=at.1-scroll;let (mut top,mut best)=(GAP,None);
    for (i,w,h) in pages {
        if y<top-GAP/2. {break;}
        best=Some((i,(at.0-(width-w*zoom)/2.)/zoom,(y-top)/zoom));
        top+=h*zoom+GAP;
    }best
}

/// Split output: file `i` is `sources[i]` with every other page dropped.
fn split_files(sources:&[Pdf])->Option<Vec<Vec<u8>>> {
    sources.iter().enumerate().map(|(i,pdf)|pdf.update(&[],&(0..sources.len()).filter(|p|*p!=i).collect())).collect()
}

pub struct PdfView {
    pdf: Option<Pdf>,
    path: Option<PathBuf>,
    save_pending: bool,
    save_fingerprint: Option<FileFingerprint>,
    title: String,
    focus: FocusHandle,
    /// Points → logical px.
    pub zoom: f32,
    /// 0 = use `zoom`; otherwise fit the page width to the pane.
    fit_width: bool,
    pub thumbs: bool,
    scroll: ScrollHandle,
    pane_w: f32,
    cache: HashMap<(usize, u32), Arc<RenderImage>>,
    pending: HashSet<(usize, u32)>,
    generation: u64,
    pane_h: Rc<std::cell::Cell<f32>>,
    pub ribbon: crate::ribbon::RibbonState,
    note: Option<SharedString>,
    /// 查找 bar: the field, the query the hits belong to, the hits, and the current one.
    find: Option<Entity<TextField>>,
    query: String,
    hits: Vec<Hit>,
    /// The scroll offset the current hit was shown at: until it changes, the hit's page is the current one.
    hit_at: f32,
    hit: usize,
    /// Text of the pages touched by selections, by page (rotated to view).
    chars: HashMap<usize, Rc<Vec<Char>>>,
    /// The selection: anchor and cursor across pages.
    sel: Option<Sel>,
    dragging: bool,
    /// The drag's last pointer position: held at an edge the autoscroll
    /// tick keeps scrolling and growing the selection.
    drag_at: Option<Point<Pixels>>,
    /// When the last autoscroll step ran (drives the per-frame cap).
    autoscrolled: Option<std::time::Instant>,
    /// The context menu: its page and window position, while open.
    menu: Option<(usize, Point<Pixels>)>,
    /// Highlight annotations per page (loaded + pending), in view space.
    annots: HashMap<usize, Vec<Anno>>,
    /// Highlights added this session, in view space, waiting for save.
    new_annots: HashMap<usize, Vec<Anno>>,
    removed_annots: HashMap<usize, Vec<usize>>,
    /// Fillable widgets per page, in view space.
    forms: HashMap<usize,Vec<FormField>>,
    /// Latest pending value per logical form field.
    form_edits: HashMap<FormId,FormEdit>,
    active_form: Option<forms::ActiveForm>,
    form_input: Entity<TextField>,
    form_menu: Option<(usize,FormId,Point<Pixels>)>,
    undo: Vec<EditState>,
    redo: Vec<EditState>,
    saved_pdf: Option<Pdf>,
    tool: Tool,
    stroke: Option<(usize, Vec<(f32,f32)>)>,
    annotations_open: bool,
    outline_open: bool,
    bookmarks: Vec<pureoffice_pdf::Bookmark>,
    dialogs: Entity<Dialogs>,
    note_target: Option<(usize, Option<usize>, (f32,f32))>,
    /// View rotation per page, degrees (0/90/180/270), unwritten so far.
    rot: HashMap<usize, i32>,
    /// Pages removed from the view, waiting for save.
    gone: HashSet<usize>,
    /// Display order: view position → pdf page index. Identity until a
    /// thumbnail drag reorders; written on save as a /Kids rewrite.
    order: Vec<usize>,
    /// The thumbnail rail's scroll + on-screen origin (for drop targeting).
    rail_scroll: ScrollHandle,
    rail_origin: Rc<std::cell::Cell<Point<Pixels>>>,
    /// A thumbnail drag: its starting view position, while held.
    thumb_drag: Option<usize>,
    /// The insertion slot the drag hovers over (visible-index space).
    thumb_target: Option<usize>,
    /// Unsaved annotation / page-operation edits exist.
    changed: bool,
    /// The scroll body's top-left in window px, from the last paint.
    origin: Rc<std::cell::Cell<Point<Pixels>>>,
    /// Embedded in 打印预览: no thumbnail rail, Esc closes the overlay.
    preview: bool,
    _subs: Vec<Subscription>,
}

impl PdfView {
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let f = cx.new(|cx| TextField::new(crate::settings::tr("查找内容", "Find"), cx));
            let sub = cx.subscribe_in(&f, window, |v, f, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.step(1, f.read(cx).text.clone(), cx),
                TextFieldEvent::ShiftSubmit => v.step(-1, f.read(cx).text.clone(), cx),
                TextFieldEvent::Cancel => {
                    v.find = None;
                    v.hits.clear();
                    v.query.clear();
                    window.focus(&v.focus);
                    cx.notify();
                }
                _ => {}
            });
            self._subs.push(sub);
            self.find = Some(f);
        }
        if let Some(f) = &self.find {
            window.focus(&f.focus_handle(cx));
        }
        cx.notify();
    }

    /// Visible pages as (pdf index, width, height) in display order: deleted
    /// pages dropped, rotated pages' sizes swapped, and any pending thumbnail
    /// reorder applied. `order` is defensive: a stale length falls back to
    /// identity so a replaced pdf never indexes out of bounds.
    fn vis(&self) -> Vec<(usize, f32, f32)> {
        let Some(pdf) = &self.pdf else { return vec![] };
        let order: Vec<usize> = if self.order.len() == pdf.pages.len() { self.order.clone() } else { (0..pdf.pages.len()).collect() };
        order
            .into_iter()
            .filter(|i| !self.gone.contains(i))
            .filter_map(|i| {
                let &(w, h) = pdf.pages.get(i)?;
                Some(if self.rot_of(i) % 180 == 0 { (i, w, h) } else { (i, h, w) })
            })
            .collect()
    }

    /// The view's extra rotation for page `i` (0/90/180/270).
    fn rot_of(&self, i: usize) -> i32 {
        *self.rot.get(&i).unwrap_or(&0)
    }

    /// Map a rendered-space rect into the view frame of a `src`×dst-rotated
    /// page of size (w, h).
    fn rot_rect(r: (f32, f32, f32, f32), deg: i32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let (x, y, rw, rh) = r;
        match deg.rem_euclid(360) {
            90 => (h - y - rh, x, rh, rw),
            180 => (w - x - rw, h - y - rh, rw, rh),
            270 => (y, w - x - rw, rh, rw),
            _ => r,
        }
    }

    /// The page under a window point and the point in that page's points.
    fn locate(&self, p: Point<Pixels>) -> Option<(usize, f32, f32)> {
        let o = self.origin.get();
        page_at(self.vis(),(f32::from(p.x-o.x),f32::from(p.y-o.y)),f32::from(self.scroll.offset().y),self.zoom,self.pane_w)
    }

    /// The page's characters, rotated into the view frame when rotated.
    fn page_chars(&mut self, page: usize) -> Rc<Vec<Char>> {
        let (pdf, rot) = (self.pdf.clone(), self.rot_of(page));
        self.chars
            .entry(page)
            .or_insert_with(|| {
                let Some(pdf) = pdf else { return Rc::new(vec![]) };
                let mut cs = pdf.chars(page);
                if rot % 360 != 0 {
                    let (w, h) = pdf.pages.get(page).copied().unwrap_or_default();
                    for c in &mut cs {
                        let (x, y, cw, ch) = Self::rot_rect((c.x, c.y, c.w, c.h), rot, w, h);
                        c.x=x;c.y=y;c.w=cw;c.h=ch;
                        for p in &mut c.quad {let (x,y,_,_)=Self::rot_rect((p.0,p.1,0.,0.),rot,w,h);*p=(x,y);}
                    }
                }
                Rc::new(cs)
            })
            .clone()
    }

    /// The selection's char range on one page: the overlap between the
    /// anchor→cursor span and that page, or None.
    fn sel_range(&self, page: usize) -> Option<(usize, usize)> {
        let (s,lo,hi)=ordered_selection(&self.order,self.sel?)?;
        let (a,c)=(s.a,s.c);let at=self.order.iter().position(|&p|p==page)?;
        let chars = self.chars.get(&page)?;
        if chars.is_empty() {
            return None;
        }
        let (from, to) = if a.0 == c.0 {
            if page != a.0 {
                return None;
            }
            (a.1.min(c.1), a.1.max(c.1))
        } else if page == a.0 {
            (a.1, chars.len() - 1)
        } else if page == c.0 {
            (0, c.1)
        } else if at > lo && at < hi {
            (0, chars.len() - 1)
        } else {
            return None;
        };
        Some((from.min(chars.len() - 1), to.min(chars.len() - 1)))
    }

    fn selected_text(&mut self) -> Option<String> {
        self.sel?;
        let mut out = String::new();
        for (p, _, _) in self.vis() {
            if self.sel_range(p).is_none() && !self.sel_spans(p) {
                continue;
            }
            let chars = self.page_chars(p);
            let Some((a, b)) = self.sel_range(p) else { continue };
            let Some(run) = chars.get(a..=b) else { continue };
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&pureoffice_pdf::text_of(run));
        }
        (!out.is_empty()).then_some(out)
    }

    /// Whether page `p` sits strictly inside the selection's page span (its
    /// whole text is selected even though its chars aren't loaded yet).
    fn sel_spans(&self, p: usize) -> bool {
        let Some(s) = self.sel else { return false };
        let Some((_,lo,hi))=ordered_selection(&self.order,s) else {return false};
        self.order.iter().position(|&page|page==p).is_some_and(|at|at>lo&&at<hi)
    }

    /// ⌘A: first char of the first page through the last of the last.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        let vis = self.vis();
        // Cross-page selections paint every page between anchor and cursor,
        // so their chars must all load.
        for (p, _, _) in &vis {
            self.page_chars(*p);
        }
        let mut nonempty=vis.iter().filter(|(p,_,_)|self.chars.get(p).is_some_and(|c|!c.is_empty()));
        let Some(&(first,_,_))=nonempty.next() else {return};
        let last=nonempty.next_back().map_or(first,|p|p.0);
        let (Some(a), Some(b)) = (self.chars.get(&first).and_then(|c| (!c.is_empty()).then_some(0)), self.chars.get(&last).and_then(|c| c.len().checked_sub(1))) else { return };
        self.sel = Some(Sel { a: (first, a), c: (last, b), word: false });
        cx.notify();
    }

    /// The selection as pending highlight rects (line boxes in view space).
    fn add_highlight(&mut self, cx: &mut Context<Self>) {
        self.add_markup(false,cx);
    }

    fn add_markup(&mut self, underline:bool, cx: &mut Context<Self>) {
        let mut additions = vec![];
        for (p, _, _) in self.vis() {
            if !self.sel_spans(p) && self.sel_range(p).is_none() {
                continue;
            }
            let chars = self.page_chars(p);
            let Some((a, b)) = self.sel_range(p) else { continue };
            let Some(run) = chars.get(a..=b) else { continue };
            let rects=pureoffice_pdf::line_rects(run);
            let quads=pureoffice_pdf::line_quads(run);
            if !rects.is_empty() { additions.push((p,Anno {rects,quads,kind:if underline {AnnoKind::Underline} else {AnnoKind::Highlight},color:annotations::ink(if underline {"blue"} else {"yellow"}),..Default::default()})); }
        }
        if !additions.is_empty() {
            self.checkpoint();
            for (p,a) in additions { self.push_annotation(p,a); }
            self.sel=None; self.annotation_changed(cx);
        } else { self.note=Some(crate::settings::tr("请先选择 PDF 文字","Select PDF text first").into()); }
        cx.notify();
    }

    /// Rotate page `i` 90° clockwise in the view; written back on save.
    fn rotate_page(&mut self, i: usize, cx: &mut Context<Self>) {
        self.finish_stroke(cx);
        self.checkpoint();
        let old = self.rot_of(i);
        let (w, h) = self.vis().iter().find(|(p, _, _)| *p == i).map(|&(_, w, h)| (w, h)).unwrap_or_default();
        *self.rot.entry(i).or_default() = (old + 90) % 360;
        self.cache.retain(|k, _| k.0 != i);
        self.chars.remove(&i);
        // Annotations rotate with the page content.
        if let Some(as_) = self.annots.get_mut(&i) {
            for a in as_ {
                annotations::rotate(a,90,w,h);
            }
        }
        if let Some(rs) = self.new_annots.get_mut(&i) {
            for r in rs.iter_mut() {
                annotations::rotate(r,90,w,h);
            }
        }
        self.rotate_forms(i,w,h);
        self.sel = None;
        self.changed = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    /// Remove page `i` from the view; its entry leaves the page tree on save.
    /// Append every page of a picked PDF to this document (context menu
    /// 「合并 PDF…」). `Pdf::merge` copies the other file's objects under
    /// fresh ids; when it returns None the merge is rejected with a toast.
    fn merge_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_stroke(cx);
        let picked = crate::devtools::take_pick();
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(crate::settings::text("合并 PDF").into()), extensions: Some(vec!["pdf".into()]) }));
        cx.spawn_in(window, async move |this, cx| {
            let path = match rx {
                Some(rx) => rx.await.ok().and_then(Result::ok).flatten().and_then(|v| v.into_iter().next()),
                None => picked.and_then(|v| v.into_iter().next()),
            };
            let Some(path) = path else { return };
            let bytes = std::fs::read(&path);
            this.update_in(cx, |v, _window, cx| {
                let merged = bytes.ok().and_then(|bytes|v.snapshot().and_then(|b|Pdf::open(b).ok()).and_then(|pdf| pdf.merge(&bytes))).and_then(|out| Pdf::open(out).ok());
                match merged {
                    Some(pdf) => {
                        v.checkpoint();
                        v.pdf = Some(pdf);
                        v.bookmarks=v.pdf.as_ref().map(Pdf::bookmarks).unwrap_or_default();
                        v.generation=v.generation.wrapping_add(1); v.pending.clear();
                        v.cache.clear();
                        v.chars.clear();
                        v.hits.clear();
                        v.sel = None;
                        v.dragging = false;
                        v.drag_at = None;
                        v.autoscrolled = None;
                        v.find = None;
                        v.query.clear(); v.hit=0;
                        v.order = (0..v.pdf.as_ref().map(|p| p.len()).unwrap_or(0)).collect();
                        v.thumb_drag = None;
                        v.thumb_target = None;
                        v.rot.clear(); v.new_annots.clear(); v.removed_annots.clear(); v.gone.clear();
                        v.annots = v
                            .pdf
                            .as_ref()
                            .map(|p| {
                                (0..p.len())
                                    .filter_map(|i| {
                                        let a = p.annots(i);
                                        (!a.is_empty()).then_some((i, a))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        v.forms=v.pdf.as_ref().map(forms::collect).unwrap_or_default();v.form_edits.clear();v.active_form=None;v.form_menu=None;
                        v.changed = true;
                        v.note=Some(crate::settings::tr("已合并 PDF，待保存修改已保留","PDF merged; pending edits retained").into());
                        cx.emit(DocViewEvent::Changed);
                        cx.emit(DocViewEvent::Toast(crate::settings::tr("已合并 PDF", "PDF merged").into()));
                    }
                    None => {
                        v.note=Some(crate::settings::tr("无法完整合并 PDF；原文件和修改均保留","Cannot merge the complete edited PDF; original and pending edits retained").into());
                        cx.emit(DocViewEvent::Toast(crate::settings::tr("这个 PDF 暂时无法合并，已跳过", "This PDF can't be merged, skipped").into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_page(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.vis().len()<=1 { self.note=Some(crate::settings::tr("PDF 至少需要保留一页","Keep at least one page in the PDF").into()); cx.notify(); return; }
        self.finish_stroke(cx);
        self.checkpoint();
        self.gone.insert(i);
        self.sel = None;
        self.changed = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    /// The file-indexed pages the selection spans (display order), or the
    /// page the context menu opened on when it sits outside the selection.
    fn keep_pages(&self, clicked: usize) -> Vec<usize> {
        let pages:Vec<_>=self.vis().into_iter().map(|p|p.0).collect();
        if let Some(s) = &self.sel
            && let (Some(a),Some(c),Some(at))=(pages.iter().position(|p|*p==s.a.0),pages.iter().position(|p|*p==s.c.0),pages.iter().position(|p|*p==clicked))
            && (a.min(c)..=a.max(c)).contains(&at)
        {
            return pages[a.min(c)..=a.max(c)].to_vec();
        }
        vec![clicked]
    }

    /// 「提取所选页…」: write the kept pages as a new file — `update` with
    /// every other page in `gone`, saved under a picked name. The document
    /// itself doesn't change.
    fn extract_pdf(&mut self, clicked: usize, window: &mut Window, cx: &mut Context<Self>) {
        let keep: HashSet<usize> = self.keep_pages(clicked).into_iter().collect();
        let Some(pdf) = self.snapshot_of(&keep).and_then(|b|Pdf::open(b).ok()) else { self.note=Some(crate::settings::tr("无法提取完整修改；修改已保留","Cannot extract complete edits; pending edits retained").into()); cx.notify(); return };
        let gone: HashSet<usize> = self.vis().iter().enumerate().filter(|(_,p)|!keep.contains(&p.0)).map(|(i,_)|i).collect();
        let out=pdf.update(&[], &gone);
        let rx = crate::transfer::save_path(&format!("{}-提取.pdf", self.title.trim_end_matches(".pdf")), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(to)=rx.await else { return };
            let result=out.ok_or_else(||"Cannot serialize extracted pages".to_string()).and_then(|out|pureoffice_core::store::write_atomic(&to,&out).map_err(|e|e.to_string()));
            let _=this.update(cx,|v,cx| { v.note=Some(match result { Ok(())=>crate::settings::tr("页面已提取；当前文档未修改","Pages extracted; current document unchanged").into(),Err(e)=>crate::localized_format!("提取失败：{}","Extraction failed: {}",e).into() }); cx.notify(); });
        })
        .detach();
    }

    /// 「拆分 PDF」: one file per visible page, into the picked directory,
    /// named `{stem}-{view page}.pdf` in display order.
    fn split_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sources)=self.split_sources() else { self.note=Some(crate::settings::tr("无法拆分完整修改；修改已保留","Cannot split complete edits; pending edits retained").into()); cx.notify(); return };
        let stem = self.title.trim_end_matches(".pdf").to_string();
        let rx = crate::devtools::take_pick().and_then(|p| p.into_iter().next());
        let prompt = rx.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(crate::settings::text("拆分 PDF").into()), extensions: None }));
        cx.spawn_in(window, async move |this, cx| {
            let dir = match prompt {
                Some(p) => p.await.ok().and_then(Result::ok).flatten().and_then(|v| v.into_iter().next()),
                None => rx,
            };
            let Some(dir) = dir else { return };
            let result=(|| -> Result<(),String> {
                let paths:Vec<_>=(0..sources.len()).map(|i|dir.join(format!("{stem}-{}.pdf",i+1))).collect();
                if paths.iter().any(|p|p.exists()) { return Err("Destination contains existing split files; choose a different directory".into()); }
                let bytes:Option<Vec<_>>=split_files(&sources);
                let bytes=bytes.ok_or("Cannot serialize all split pages")?;
                for (path,bytes) in paths.iter().zip(bytes) { pureoffice_core::store::write_atomic(path,&bytes).map_err(|e|format!("{}: {e}",path.display()))?; }
                Ok(())
            })();
            let _=this.update(cx,|v,cx| { v.note=Some(match result { Ok(())=>crate::settings::tr("页面已拆分；当前文档未修改","Pages split; current document unchanged").into(),Err(e)=>crate::localized_format!("拆分未全部完成：{}","Split did not complete: {}",e).into() }); cx.notify(); });
        })
        .detach();
    }

    /// Finish a thumbnail drag: insert the dragged page at `target` (visible
    /// space), dry-run `Pdf::reorder` first so unsupported trees simply snap
    /// back with a toast instead of corrupting the view.
    fn move_thumb(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        let vis: Vec<usize> = self.vis().iter().map(|t| t.0).collect();
        // `order` holds file indices (gone pages included): locate positions
        // by value, not by the visible slot.
        let Some(pos) = self.order.iter().position(|&p| p == vis[from]) else { return };
        let previous=EditState::capture(self);
        let removed = self.order.remove(pos);
        let insert = if to == vis.len() { self.order.len() } else { self.order.iter().position(|&p| p == vis[to]).unwrap_or(self.order.len()) };
        self.order.insert(insert, removed);
        let ok = self.pdf.as_ref().is_some_and(|p| p.reorder(&self.order).is_some());
        if ok {
            self.push_history(previous);
            self.changed = true;
            cx.emit(DocViewEvent::Changed);
        } else {
            self.order = previous.order;
            cx.emit(DocViewEvent::Toast(crate::settings::tr("这个 PDF 的结构不支持重排", "This PDF's structure doesn't allow reordering").into()));
        }
        cx.notify();
    }

    /// Pending edits as `update()` arguments: per page, view-space rects
    /// mapped back to rendered space and absolute /Rotate.
    fn edits(&self) -> (Vec<(usize, PageEdit)>, HashSet<usize>) {
        let mut edits = vec![];
        if let Some(pdf) = &self.pdf {
            for (i, rects) in &self.new_annots {
                let (w, h) = pdf.pages.get(*i).copied().unwrap_or_default();
                // View rects live in the rotated frame; map back with the
                // counter-rotation over the rotated size.
                let (w, h) = if self.rot_of(*i) % 180 != 0 { (h, w) } else { (w, h) };
                let inv = (360 - self.rot_of(*i)) % 360;
                let annotations = rects.iter().cloned().map(|mut a| { annotations::rotate(&mut a,inv,w,h); a }).collect();
                edits.push((*i, PageEdit { annotations, ..Default::default() }));
            }
            for (&i,removed) in &self.removed_annots {
                if let Some(e)=edits.iter_mut().find(|e|e.0==i) {e.1.removed_annots=removed.clone();}
                else {edits.push((i,PageEdit {removed_annots:removed.clone(),..Default::default()}));}
            }
            for (&i, &d) in &self.rot {
                let rotate = (pdf.rotate(i) + d) % 360;
                if let Some(e) = edits.iter_mut().find(|e| e.0 == i) {
                    e.1.rotate = Some(rotate);
                } else {
                    edits.push((i, PageEdit { rotate: Some(rotate), ..Default::default() }));
                }
            }
        }
        (edits, self.gone.clone())
    }

    fn snapshot(&self) -> Option<Vec<u8>> {
        let (edits, gone) = self.edits();
        self.pdf.as_ref()?.edited_bytes_with_forms(&edits, &gone, &self.order,&self.form_edits.values().cloned().collect::<Vec<_>>())
    }

    /// Pending page edits and form values that show on the file pages in
    /// `pages`. Pages dropped from the page tree stay in the bytes, so
    /// extracted or split files must not get values entered elsewhere.
    fn pending_on(&self, pages: &HashSet<usize>) -> (Vec<(usize, PageEdit)>, Vec<FormEdit>) {
        let (mut edits, _) = self.edits();
        edits.retain(|(i, _)| pages.contains(i));
        let forms=self.form_edits.values().filter(|e|pages.iter().any(|p|self.forms.get(p).is_some_and(|f|f.iter().any(|f|f.field==e.field)))).cloned().collect();
        (edits, forms)
    }

    /// `snapshot` with only the edits of `pages` (see `pending_on`).
    fn snapshot_of(&self, pages: &HashSet<usize>) -> Option<Vec<u8>> {
        let (edits, forms) = self.pending_on(pages);
        self.pdf.as_ref()?.edited_bytes_with_forms(&edits, &self.gone, &self.order, &forms)
    }

    /// The snapshot each split file is cut from, per visible page: pages
    /// with their own edits get their own, the rest share an edit-free one.
    fn split_sources(&self) -> Option<Vec<Pdf>> {
        let base = Pdf::open(self.snapshot_of(&HashSet::new())?).ok()?;
        self.vis().iter().map(|&(p, _, _)| {
            let own = HashSet::from([p]);
            let (edits, forms) = self.pending_on(&own);
            if edits.is_empty() && forms.is_empty() { Some(base.clone()) } else { Pdf::open(self.snapshot_of(&own)?).ok() }
        }).collect()
    }

    fn save_approved(&mut self, path: PathBuf, target: SaveTarget, cx: &mut Context<Self>) {
        self.finish_stroke(cx);
        let result = (|| -> Result<_, String> {
            let bytes = self.snapshot().ok_or_else(|| crate::settings::tr("无法完整保存 PDF 修改；原文件和修改均保留", "Cannot serialize all PDF edits; original and pending edits retained").to_string())?;
            let fresh = Pdf::open(bytes.clone()).map_err(|e| e.to_string())?;
            let fingerprint=target.write(&path, &bytes).map_err(|e| e.to_string())?;
            Ok((fresh,fingerprint))
        })();
        match result {
            Ok((fresh,fingerprint)) => {
                self.save_fingerprint = fingerprint;
                self.bookmarks=fresh.bookmarks();
                self.order = (0..fresh.len()).collect();
                self.annots = (0..fresh.len()).filter_map(|i| { let a = fresh.annots(i); (!a.is_empty()).then_some((i, a)) }).collect();
                self.title=path.file_name().map(|n|n.to_string_lossy().into_owned()).unwrap_or_else(||self.title.clone());
                self.generation=self.generation.wrapping_add(1); self.pending.clear(); self.hits.clear(); self.query.clear(); self.hit=0;
                self.forms=forms::collect(&fresh);self.saved_pdf=Some(fresh.clone()); self.pdf = Some(fresh); self.path = Some(path); self.cache.clear(); self.chars.clear();
                self.new_annots.clear(); self.removed_annots.clear(); self.rot.clear(); self.gone.clear(); self.sel = None;
                self.form_edits.clear();self.active_form=None;self.form_menu=None;
                self.changed = false; self.note = None;
                cx.emit(DocViewEvent::Saved);
            }
            Err(e) => { self.note = Some(crate::localized_format!("无法保存：{}；原文件和修改均保留", "Cannot save: {}; original and pending edits retained",e).into()); }
        }
        cx.notify();
    }

    /// Search when the query changed, then move to the next / previous hit.
    fn step(&mut self, dir: i32, query: String, cx: &mut Context<Self>) {
        if query != self.query {
            self.hits = self.pdf.as_ref().map(|p| p.search(&query)).unwrap_or_default();
            self.query = query;
            self.hit = if dir > 0 { 0 } else { self.hits.len().saturating_sub(1) };
        } else if !self.hits.is_empty() {
            self.hit = (self.hit as i32 + dir).rem_euclid(self.hits.len() as i32) as usize;
        }
        if let Some(h) = self.hits.get(self.hit) {
            // Scroll so the match sits a third of the way down the pane.
            let y = self.y_of(h.page) + h.rects[0].1 * self.zoom - 160.;
            let max = self.vis().iter().map(|(_, _, h)| h * self.zoom + GAP).sum::<f32>() + GAP - self.pane_h.get();
            self.hit_at = -y.min(max).max(0.);
            self.scroll.set_offset(point(px(0.), px(self.hit_at)));
        }
        cx.notify();
    }

    /// Page `i` (pdf index)'s top in scroll-body points.
    fn y_of(&self, ix: usize) -> f32 {
        let mut y = GAP;
        for (i, _, h) in self.vis() {
            if i == ix {
                return y;
            }
            y += h * self.zoom + GAP;
        }
        y
    }

    /// The page occupying the most of the viewport (0-based among visible),
    /// or the one with the match 查找 just went to: near the foot of a page
    /// that is the page above.
    pub fn current(&self) -> usize {
        if let Some(h) = self.hits.get(self.hit) && (f32::from(self.scroll.offset().y) - self.hit_at).abs() < 1.
            && let Some(at) = self.vis().iter().position(|(i, _, _)| *i == h.page) { return at }
        most_visible_page(self.vis().iter().map(|(_,_,h)|h*self.zoom),-f32::from(self.scroll.offset().y),self.pane_h.get())
    }

    /// Harness-only scroll nudge (devtools `pdf-scroll`), clamped to the
    /// document's last page so it can't overscroll into blank space.
    #[cfg(feature = "devtools")]
    pub fn harness_scroll(&mut self, dy: f32, cx: &mut Context<Self>) {
        let off = f32::from(self.scroll.offset().y);
        let max = self.vis().iter().map(|(_, _, h)| h * self.zoom + GAP).sum::<f32>() + GAP - self.pane_h.get();
        self.scroll.set_offset(point(px(0.), px((off + dy).clamp(-max.max(0.), 0.))));
        cx.notify();
    }

    /// Harness-only selection seed (devtools `pdf-select`).
    #[cfg(feature = "devtools")]
    pub fn harness_select(&mut self, a_page: usize, a_char: usize, c_page: usize, c_char: usize, cx: &mut Context<Self>) {
        self.sel = Some(Sel { a: (a_page, a_char), c: (c_page, c_char), word: false });
        cx.notify();
    }

    /// Grow the selection to `p` (a window point): the same word-aware
    /// extend the move handler runs, shared with the autoscroll tick. True
    /// when the selection moved.
    fn extend_sel(&mut self, p: Point<Pixels>) -> bool {
        let Some(s) = self.sel else { return false };
        let Some((pg, x, y)) = self.locate(p) else { return false };
        let chars = self.page_chars(pg);
        let Some(i) = pureoffice_pdf::nearest(&chars, x, y) else { return false };
        // Word selections extend to word edges.
        let i = if s.word { pureoffice_pdf::word_at(&chars, i).map(|(a, b)| if selection_after(&self.order,s.a,(pg,i)) { b } else { a }).unwrap_or(i) } else { i };
        self.sel = Some(Sel { c: (pg, i), ..s });
        true
    }

    /// While a drag holds the cursor within 60px of the viewport's top or
    /// bottom edge, keep scrolling: throttled to ~600px/s and never more
    /// than 60px in a frame, clamped so the last page stays in view. The
    /// selection follows the pages sliding under the held cursor.
    fn autoscroll(&mut self, window: &mut Window) {
        let (Some(at), true) = (self.drag_at, self.dragging) else {
            self.autoscrolled = None;
            return;
        };
        let o = self.origin.get();
        let py = f32::from(at.y - o.y);
        let h = self.pane_h.get();
        let dir = if py < 60. { -1. } else if py > h - 60. { 1. } else { 0. };
        if dir == 0. {
            self.autoscrolled = None;
            return;
        }
        let now = std::time::Instant::now();
        let dt = self.autoscrolled.map_or(0., |t| (now - t).as_secs_f32().min(0.1));
        self.autoscrolled = Some(now);
        let content = self.vis().iter().map(|(_, _, ph)| ph * self.zoom + GAP).sum::<f32>() + GAP;
        let max = (content - h).max(0.);
        let off = f32::from(self.scroll.offset().y);
        self.scroll.set_offset(point(px(0.), px((off - dir * (600. * dt).min(60.)).clamp(-max, 0.))));
        self.extend_sel(at);
        window.request_animation_frame();
    }

    /// Scroll to a visible-page position (0-based among visible pages).
    pub fn go(&mut self, ix: usize, cx: &mut Context<Self>) {
        let vis = self.vis();
        let Some(&(i, _, _)) = vis.get(ix.min(vis.len().saturating_sub(1))) else { return };
        let y = self.y_of(i) - GAP;
        self.scroll.set_offset(point(px(0.), px(-y)));
        cx.notify();
    }

    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        let page = self.current();
        self.fit_width = false;
        self.sel = None;
        self.zoom = z.clamp(0.1, 6.);
        self.go(page, cx);
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.fit_width = true;
        cx.notify();
    }

    fn request(&mut self, ix: usize, key: u32, scale: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pdf) = self.pdf.clone() else { return };
        if !self.pending.insert((ix, key)) {
            return;
        }
        let generation=self.generation;
        let preview=self.preview;
        let task = cx.background_executor().spawn(async move { if key==THUMB_KEY||preview {pdf.render(ix,scale)} else {pdf.render_editor(ix, scale)} });
        cx.spawn_in(window, async move |this, cx| {
            let bm = task.await;
            this.update(cx, |v, cx| {
                if generation!=v.generation { return; }
                v.pending.remove(&(ix, key));
                if let Some(bm) = bm
                    && let Some(mut buf) = image::RgbaImage::from_raw(bm.width, bm.height, bm.rgba)
                {
                    for p in buf.pixels_mut() {
                        p.0.swap(0, 2);
                    }
                    // View rotation is a cheap post-pass on the raster.
                    buf = match v.rot_of(ix) {
                        90 => image::imageops::rotate90(&buf),
                        180 => image::imageops::rotate180(&buf),
                        270 => image::imageops::rotate270(&buf),
                        _ => buf,
                    };
                    // Keep only this zoom's pages (and the thumbnails).
                    v.cache.retain(|k, _| k.1 == key || k.1 == THUMB_KEY);
                    v.cache.insert((ix, key), Arc::new(RenderImage::new(vec![image::Frame::new(buf)])));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

const THUMB_KEY: u32 = u32::MAX;

impl Focusable for PdfView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<DocViewEvent> for PdfView {}

impl crate::compatibility::CompatibleSave for PdfView {
    fn save_pending(&self) -> bool {self.save_pending}
    fn set_save_pending(&mut self,pending:bool) {self.save_pending=pending;}
    fn save_fingerprint(&self) -> Option<FileFingerprint> {self.save_fingerprint}
    fn write_approved(&mut self,path:PathBuf,target:SaveTarget,cx:&mut Context<Self>) {self.save_approved(path,target,cx);}
}

impl DocView for PdfView {
    const FAMILY: Family = Family::Pdf;
    fn modal_open(&self, cx: &App) -> bool { self.save_pending||self.dialogs.read(cx).active.is_some() }

    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut save_fingerprint=None;
        let (pdf, path, title, note) = match open {
            DocOpen::File(p) => {
                let title = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match crate::save_conflict::read_file(p).map_err(|e| e.to_string()).and_then(|(bytes,fingerprint)| {
                    save_fingerprint=Some(fingerprint);
                    Pdf::open(bytes).map_err(|e| e.to_string())
                }) {
                    Ok(pdf) => (Some(pdf), Some(p.clone()), title, None),
                    Err(e) => (None, Some(p.clone()), title, Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into())),
                }
            }
            // 打印预览: in-memory bytes, no file to bind to.
            DocOpen::Preview { title, bytes } => match Pdf::open(bytes.clone()) {
                Ok(pdf) => (Some(pdf), None, title.clone(), None),
                Err(e) => (None, None, title.clone(), Some(crate::localized_format!("无法预览：{}", "Cannot preview: {}", e).into())),
            },
            DocOpen::Backup(meta, bytes) => match Pdf::open(bytes.clone()) {
                Ok(pdf) => (Some(pdf), None, meta.title.clone(), None),
                Err(e) => (None, None, meta.title.clone(), Some(e.to_string().into())),
            },
            _ => (None, None, "PDF".into(), None),
        };
        let preview = matches!(open, DocOpen::Preview { .. });
        // `annots()` already maps to rendered (post-/Rotate) space, so the
        // view frame only differs by `self.rot` deltas — zero at open. Print
        // preview renders native appearances (`Pdf::render`), so it gets no
        // overlays: they would paint every annotation a second time.
        let annots: HashMap<usize, Vec<Anno>> = pdf
            .as_ref()
            .filter(|_| !preview)
            .map(|p| {
                (0..p.len())
                    .filter_map(|i| {
                        let a = p.annots(i);
                        (!a.is_empty()).then_some((i, a))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let forms=if preview {HashMap::new()} else {pdf.as_ref().map(forms::collect).unwrap_or_default()};
        let order = pdf.as_ref().map(|p| (0..p.len()).collect()).unwrap_or_default();
        let changed=matches!(open,DocOpen::Backup(..));
        let saved_pdf=(!changed).then(||pdf.clone()).flatten();
        let bookmarks=pdf.as_ref().map(Pdf::bookmarks).unwrap_or_default();
        let dialogs=cx.new(|cx|{let mut d=Dialogs::new(window,cx);d.family=Family::Pdf;d});
        let form_input=cx.new(|cx|{let mut f=TextField::new(crate::settings::tr("表单","Form"),cx);f.tab_events=true;f.history_events=true;f});
        let form_sub=cx.subscribe_in(&form_input,window,|v,_,ev:&TextFieldEvent,window,cx|match ev {
            TextFieldEvent::Changed=>v.form_text_changed(cx),
            TextFieldEvent::Submit=>v.close_form_editor(window,cx),
            TextFieldEvent::Cancel=>v.cancel_form_editor(window,cx),
            TextFieldEvent::Undo=>{v.history(false,cx);v.close_form_editor(window,cx);},
            TextFieldEvent::Redo=>{v.history(true,cx);v.close_form_editor(window,cx);},
            TextFieldEvent::Tab=>v.step_form(false,window,cx),
            TextFieldEvent::ShiftTab=>v.step_form(true,window,cx),
            _=>{}
        });
        let sub=cx.subscribe_in(&dialogs,window,|v,_,ev:&DialogEvent,window,cx| {
            match ev {
                DialogEvent::Result(DialogResult::EditComment {text,..})=>v.apply_note(text,cx),
                DialogEvent::Cancelled=>v.note_target=None,
                _=>{}
            }
            window.focus(&v.focus);cx.notify();
        });
        PdfView { pdf, path, title, save_pending:false, save_fingerprint, focus: cx.focus_handle(), zoom: 1., fit_width: true, thumbs: !preview, scroll: ScrollHandle::new(), pane_w: 800., cache: HashMap::new(), pending: HashSet::new(), generation:0, pane_h:Rc::new(std::cell::Cell::new(600.)), ribbon: Default::default(), note, find: None, query: String::new(), hits: vec![], hit_at: 0., hit: 0, chars: HashMap::new(), sel: None, dragging: false, drag_at: None, autoscrolled: None, menu: None, annots, new_annots: HashMap::new(), removed_annots:HashMap::new(),forms,form_edits:HashMap::new(),active_form:None,form_input,form_menu:None,undo:vec![],redo:vec![],saved_pdf,tool:Tool::Select,stroke:None,annotations_open:false,outline_open:false,bookmarks,dialogs,note_target:None, rot: HashMap::new(), gone: HashSet::new(), order, rail_scroll: ScrollHandle::new(), rail_origin: Rc::new(std::cell::Cell::new(point(px(0.), px(0.)))), thumb_drag: None, thumb_target: None, changed, origin: Rc::new(std::cell::Cell::new(point(px(0.), px(0.)))), preview, _subs: vec![sub,form_sub] }
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.title.clone().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        self.changed || (self.pdf.is_some() && self.path.is_none() && !self.preview)
    }

    /// Annotations, rotations and deletions append one incremental update to
    /// the file (or to the 另存为 target). Read-only files keep the copy.
    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_pending {return;}
        if as_copy || self.path.is_none() {
            let rx = crate::transfer::save_path(&self.title, cx);
            cx.spawn_in(window, async move |this, cx| {
                let path=rx.await;
                let _ = this.update_in(cx, |v,window,cx| {
                    if let Some(to)=path {crate::compatibility::request(v,to,window,cx);}
                    crate::office::restore_editor_focus(window,cx.entity_id(),cx);
                });
            })
            .detach();
            return;
        }
        let Some(path) = self.path.clone() else { return };
        if !self.changed {
            return;
        }
        crate::compatibility::request(self,path,window,cx);
    }

    fn command(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            DocCommand::Find => self.open_find(window, cx),
            DocCommand::ZoomIn => self.set_zoom(self.zoom * 1.2, cx),
            DocCommand::ZoomOut => self.set_zoom(self.zoom / 1.2, cx),
            DocCommand::ZoomReset => self.set_zoom(1., cx),
            DocCommand::ZoomPageWidth => self.fit(cx),
            DocCommand::ToggleNav => {
                self.thumbs = !self.thumbs;
                cx.notify();
            }
            _ => {}
        }
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        (!self.preview).then(|| crate::ribbon::render(&ribbon(), self, window, cx))
    }

    /// 打印预览: the raw bytes plus the session's edits as one incremental
    /// update (same bytes ⌘S would write).
    fn pdf_bytes(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Vec<u8>> {
        self.snapshot()
    }

    fn backup_snapshot(&self, _cx: &App) -> Option<Vec<u8>> {
        self.snapshot()
    }

    fn backup_ext(&self) -> &'static str {
        "pdf"
    }

    fn status_items(&self, _cx: &App) -> Vec<SharedString> {
        let mut v: Vec<SharedString> = self.note.iter().cloned().collect();
        if self.pdf.is_some() {
            v.push(crate::localized_format!("第 {} 页，共 {} 页", "Page {} of {}", self.current() + 1, self.vis().len()).into());
        }
        v
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        "PDF"
    }

    fn zoom_pct(&self, _cx: &App) -> u32 {
        (self.zoom * 100.).round() as u32
    }

    fn commands(&self) -> Vec<crate::ribbon::CmdInfo> {
        ribbon().infos()
    }

    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        ribbon().run(id, self, window, cx)
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(_pdf) = self.pdf.clone() else {
            return div().size_full().flex().items_center().justify_center().bg(fluent::window_bg()).text_color(fluent::text_secondary()).child(self.note.clone().unwrap_or_default()).into_any_element();
        };
        self.autoscroll(window);
        let vp = window.viewport_size();
        self.pane_w = (f32::from(vp.width) - if self.thumbs || self.outline_open { RAIL_W } else { 0. } - if self.annotations_open { annotations::PANEL_W } else {0.}).max(120.);
        if self.fit_width {
            let widest = self.vis().iter().map(|p| p.1).fold(1., f32::max);
            self.zoom = ((self.pane_w - 2. * GAP - 16.) / widest).clamp(0.1, 6.);
        }
        let dpr = window.scale_factor();
        let key = (self.zoom * dpr * 100.).round() as u32;
        let scale = self.zoom * dpr;
        // Pages within a screen of the viewport.
        let top = -f32::from(self.scroll.offset().y);
        let h = f32::from(vp.height);
        let mut y = GAP;
        let mut pages = vec![];
        let vis = self.vis();
        for &(i, w, ph) in &vis {
            let (pw, phh) = (w * self.zoom, ph * self.zoom);
            let near = y + phh > top - h && y < top + 2. * h;
            if near && !self.cache.contains_key(&(i, key)) {
                self.request(i, key, scale, window, cx);
            }
            let image = near.then(|| self.cache.get(&(i, key)).cloned()).flatten();
            let marks: Vec<AnyElement> = if near {
                let (z, current, rot, fw, fh) = (self.zoom, self.hit, self.rot_of(i), w, ph);
                // Hit rects live in file space; rotate them with the page.
                let (fw, fh) = if rot % 180 != 0 { (fh, fw) } else { (fw, fh) };
                self.hits.iter().enumerate().filter(|(_, h)| h.page == i).flat_map(|(n, h)| {
                    let cur = n == current;
                    h.rects.iter().map(move |&r| {
                        let (x, y, w, hh) = Self::rot_rect(r, rot, fw, fh);
                        div().absolute().left(px(x * z)).top(px(y * z)).w(px(w * z)).h(px(hh * z)).bg(if cur { hsla(0.08, 1., 0.5, 0.45) } else { hsla(0.14, 1., 0.5, 0.35) }).into_any_element()
                    })
                }).collect()
            } else {
                vec![]
            };
            let sel_marks: Vec<AnyElement> = if near {
                if self.sel.is_some() {
                    self.page_chars(i);
                }
                let z = self.zoom;
                self.sel_range(i)
                    .and_then(|(a, b)| self.chars.get(&i).and_then(|c| c.get(a..=b).map(|run| run.to_vec())))
                    .map(|run| pureoffice_pdf::line_rects(&run).into_iter().map(|(x, y, w, hh)| div().absolute().left(px(x * z)).top(px(y * z)).w(px(w * z)).h(px(hh * z)).bg(hsla(0.58, 0.9, 0.5, 0.3)).into_any_element()).collect())
                    .unwrap_or_default()
            } else {
                vec![]
            };
            let anno_marks: Vec<AnyElement> = if near {
                self.annotation_marks(i,self.zoom,cx)
            } else {
                vec![]
            };
            let form_marks: Vec<AnyElement> = if near {
                self.form_marks(i,self.zoom,cx)
            } else {
                vec![]
            };
            pages.push(
                div()
                    .relative()
                    .w(px(pw))
                    .h(px(phh))
                    .flex_none()
                    .bg(gpui::white())
                    .shadow_md()
                    .children(image.map(|im| img(ImageSource::Render(im)).size_full()))
                    .children(form_marks)
                    .children(anno_marks)
                    .children(sel_marks)
                    .children(marks),
            );
            y += phh + GAP;
        }
        let body = div()
            .id("pdf-pages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(hex(0xE6E6E6))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .cursor(CursorStyle::IBeam)
            .when(self.tool!=Tool::Select,|d|d.cursor(CursorStyle::Crosshair))
            .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, window, cx| {
                window.focus(&v.focus);
                v.dragging = false;
                v.menu = None;
                v.close_form_editor(window,cx);
                v.sel = None;
                if v.annotation_down(ev.position,window,cx) {return;}
                if let Some((page, x, y)) = v.locate(ev.position) {
                    let chars = v.page_chars(page);
                    if let Some(i) = pureoffice_pdf::nearest(&chars, x, y) {
                        v.sel = if ev.click_count == 2 {
                            // Double click: the word around the hit.
                            pureoffice_pdf::word_at(&chars, i).map(|(a, b)| Sel { a: (page, a), c: (page, b), word: true }).or(Some(Sel { a: (page, i), c: (page, i), word: true }))
                        } else {
                            Some(Sel { a: (page, i), c: (page, i), word: false })
                        };
                        v.dragging = v.sel.is_some();
                        v.drag_at = v.dragging.then_some(ev.position);
                    }
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|v, ev: &MouseDownEvent, _, cx| {
                let at = v.locate(ev.position);
                // Right-click inside the selection keeps it; elsewhere the
                // word under the cursor is selected first.
                let inside = at.is_some_and(|(p, x, y)| {
                    v.sel_spans(p)
                        || v.sel_range(p).is_some_and(|(a, b)| {
                            v.chars.get(&p).and_then(|c| c.get(a..=b)).is_some_and(|run| run.iter().any(|ch| x >= ch.x - 1. && x <= ch.x + ch.w + 1. && y >= ch.y - 2. && y <= ch.y + ch.h + 2.))
                        })
                });
                if !inside {
                    v.sel = None;
                    if let Some((page, x, y)) = at {
                        let chars = v.page_chars(page);
                        if let Some(i) = pureoffice_pdf::nearest(&chars, x, y) {
                            v.sel = pureoffice_pdf::word_at(&chars, i).map(|(a, b)| Sel { a: (page, a), c: (page, b), word: true }).or(Some(Sel { a: (page, i), c: (page, i), word: false }));
                        }
                    }
                }
                v.menu = Some((at.map(|(p, _, _)| p).unwrap_or(0), ev.position));
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, _, cx| {
                if v.annotation_move(ev.position,ev.pressed_button==Some(MouseButton::Left),cx) {return;}
                if !v.dragging || ev.pressed_button != Some(MouseButton::Left) {
                    v.dragging = false;
                    v.drag_at = None;
                    v.autoscrolled = None;
                    return;
                }
                let Some(s) = v.sel else { return };
                v.drag_at = Some(ev.position);
                if let Some((p, x, y)) = v.locate(ev.position) {
                    let chars = v.page_chars(p);
                    if let Some(i) = pureoffice_pdf::nearest(&chars, x, y) {
                        // Word selections extend to word edges.
                        let i = if s.word { pureoffice_pdf::word_at(&chars, i).map(|(a, b)| if selection_after(&v.order,s.a,(p,i)) { b } else { a }).unwrap_or(i) } else { i };
                        v.sel = Some(Sel { c: (p, i), ..s });
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, cx| {
                v.finish_stroke(cx);
                v.dragging = false;
                v.drag_at = None;
                v.autoscrolled = None;
            }))
            .child(div().w_full().py(px(GAP)).flex().flex_col().items_center().gap(px(GAP)).children(pages));
        let body=div().relative().flex_1().min_h_0().min_w_0().flex().flex_col().child(body)
            .child(canvas({ let o=self.origin.clone();let h=self.pane_h.clone();move |b,_,_|{o.set(b.origin);h.set(f32::from(b.size.height));} },|_,_,_,_|{}).absolute().top_0().left_0().size_full());
        let current = self.current();
        let rail = (self.thumbs && !self.outline_open).then(|| {
            let mut thumbs: Vec<AnyElement> = vec![];
            // While dragging, a 2px accent bar marks the insertion slot.
            let target = self.thumb_target;
            let marker = |vix: usize, w: f32| {
                (target == Some(vix))
                    .then(|| div().w(px(w)).h(px(2.)).flex_none().bg(fluent::accent(Family::Pdf)).rounded(px(1.)).into_any_element())
            };
            for (vix, &(i, w, ph)) in vis.iter().enumerate() {
                if let Some(m) = marker(vix, THUMB_W + 12.) {
                    thumbs.push(m);
                }
                let s = THUMB_W / w.max(1.);
                if !self.cache.contains_key(&(i, THUMB_KEY)) && i < 400 {
                    self.request(i, THUMB_KEY, s * dpr, window, cx);
                }
                let image = self.cache.get(&(i, THUMB_KEY)).cloned();
                thumbs.push(
                    div()
                        .id(("pdf-thumb", i))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.))
                        .p(px(6.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(vix == current, |d| d.bg(fluent::accent_soft(Family::Pdf)))
                        .hover(|d| d.bg(fluent::hover()))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, _| {
                            v.thumb_drag = Some(vix);
                        }))
                        .child(div().w(px(THUMB_W)).h(px(ph * s)).bg(gpui::white()).border_1().border_color(if vix == current { fluent::accent(Family::Pdf) } else { fluent::divider() }).children(image.map(|im| img(ImageSource::Render(im)).size_full())))
                        .child(div().text_size(px(11.)).text_color(fluent::text_secondary()).child((vix + 1).to_string()))
                        .into_any_element(),
                );
            }
            if let Some(m) = marker(vis.len(), THUMB_W + 12.) {
                thumbs.push(m);
            }
            let rail=div()
                .id("pdf-rail")
                .w(px(RAIL_W))
                .h_full()
                .flex_none()
                .overflow_y_scroll()
                .track_scroll(&self.rail_scroll)
                .bg(fluent::window_bg())
                .border_r_1()
                .border_color(fluent::divider())
                .py(px(8.))
                .flex()
                .flex_col()
                .items_center()
                .children(thumbs);
            div().relative().w(px(RAIL_W)).h_full().flex_none().child(rail)
                .child(canvas({let o=self.rail_origin.clone();move |b,_,_|o.set(b.origin)},|_,_,_,_|{}).absolute().top_0().left_0().size_full())
        });
        let status = (!self.query.is_empty()).then(|| if self.hits.is_empty() { crate::settings::tr("无匹配", "No matches").to_string() } else { format!("{} / {}", self.hit + 1, self.hits.len()) });
        let bar = self.find.clone().map(|f| {
            let btn = |id: &'static str, icon: &'static str| div().id(id).size(px(24.)).flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|d| d.bg(fluent::hover())).child(fluent::icon(icon, 14., fluent::text_secondary()));
            div()
                .h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .bg(fluent::window_bg())
                .border_b_1()
                .border_color(fluent::divider())
                .child(fluent::icon("search", 16., fluent::text_secondary()))
                .child(div().w(px(240.)).h(px(24.)).px(px(6.)).flex().items_center().bg(fluent::surface()).border_1().border_color(fluent::stroke()).rounded(px(4.)).child(f.clone()))
                .child(btn("pdf-find-prev", "chevron_up").on_click(cx.listener(|v, _, _, cx| { let q = v.find.as_ref().map(|f| f.read(cx).text.clone()).unwrap_or_default(); v.step(-1, q, cx) })))
                .child(btn("pdf-find-next", "chevron_down").on_click(cx.listener(|v, _, _, cx| { let q = v.find.as_ref().map(|f| f.read(cx).text.clone()).unwrap_or_default(); v.step(1, q, cx) })))
                .child(div().text_size(px(12.)).text_color(fluent::text_secondary()).children(status))
                .child(div().flex_1())
                .child(btn("pdf-find-close", "dismiss").on_click(cx.listener(|v, _, window, cx| { v.find = None; v.hits.clear(); v.query.clear(); window.focus(&v.focus); cx.notify() })))
        });
        let notice=self.note.clone().map(|note|div().id("pdf-notice").flex_none().flex().items_center().gap(px(12.)).px(px(12.)).py(px(8.)).bg(fluent::surface()).text_color(fluent::text()).text_size(px(12.)).border_b_1().border_color(fluent::stroke()).child(div().flex_1().min_w_0().child(note)).child(div().id("pdf-notice-close").cursor_pointer().px(px(8.)).child(crate::settings::tr("关闭","Dismiss")).on_click(cx.listener(|v,_,_,cx| { v.note=None; cx.notify(); }))));
        let content = div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col().children(notice).children(bar).child(body);
        div()
            .size_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .track_focus(&self.focus)
            .key_context("Pdf")
            .on_action(cx.listener(|v,_:&crate::writer::Undo,window,cx|{if v.focus.is_focused(window) {v.history(false,cx);cx.stop_propagation();}}))
            .on_action(cx.listener(|v,_:&crate::writer::Redo,window,cx|{if v.focus.is_focused(window) {v.history(true,cx);cx.stop_propagation();}}))
            .on_action(cx.listener(|v,_:&crate::editor::keymap::Undo,window,cx|{if v.focus.is_focused(window) {v.history(false,cx);cx.stop_propagation();}}))
            .on_action(cx.listener(|v,_:&crate::editor::keymap::Redo,window,cx|{if v.focus.is_focused(window) {v.history(true,cx);cx.stop_propagation();}}))
            // ⌘C is the writer's `Copy` action in the Office context.
            .on_action(cx.listener(|v, _: &crate::writer::Copy, window, cx| {
                if v.focus.is_focused(window)
                    && let Some(t) = v.selected_text()
                {
                    crate::clipboard::write_text(t, cx);
                    cx.stop_propagation();
                }
            }))
            // ⌘A likewise.
            .on_action(cx.listener(|v, _: &crate::writer::SelectAll, window, cx| {
                if v.focus.is_focused(window) {
                    v.select_all(cx);
                    cx.stop_propagation();
                }
            }))
            // Thumbnail drag: track the insertion slot from the pointer's
            // position against cumulative thumb heights (rail scroll folded
            // in), and on release either reorder or treat it as a click.
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, _, cx| {
                if v.thumb_drag.is_none() {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    v.thumb_drag = None;
                    v.thumb_target = None;
                    return;
                }
                let ro = v.rail_origin.get();
                // Pointer y in rail-content space (scroll folded in, padding
                // out): the slot is the first thumb whose middle sits below it.
                let ry = f32::from(ev.position.y - ro.y) - f32::from(v.rail_scroll.offset().y) - 8.;
                let mut y = 0.;
                let mut slot = 0;
                for &(_, w, h) in &v.vis() {
                    let th = h * (THUMB_W / w.max(1.)) + 15.;
                    if ry < y + 6. + th / 2. + 6. {
                        break;
                    }
                    y += th + 12.;
                    slot += 1;
                }
                v.thumb_target = Some(slot);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _ev: &MouseUpEvent, _, cx| {
                v.finish_stroke(cx);
                let Some(from) = v.thumb_drag.take() else { return };
                let target = v.thumb_target.take();
                v.thumb_drag = None;
                if let Some(to) = target
                    && to != from
                {
                    v.move_thumb(from, to, cx);
                } else {
                    v.go(from, cx);
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| match ev.keystroke.key.as_str() {
                "pagedown" | "right" => {
                    let c = v.current();
                    v.go(c + 1, cx)
                }
                "pageup" | "left" => {
                    let c = v.current();
                    v.go(c.saturating_sub(1), cx)
                }
                "home" => v.go(0, cx),
                "end" => v.go(usize::MAX, cx),
                "escape" => {
                    if v.preview {
                        cx.emit(DocViewEvent::Cancel);
                    } else {
                        v.menu = None;
                        v.close_form_editor(window,cx);
                        v.stroke=None;v.tool=Tool::Select;v.note=None;
                        cx.notify();
                    }
                }
                _ => {}
            }))
            .children(rail)
            .children(self.outline_panel(cx))
            .child(content)
            .children(self.annotation_panel(cx))
            .child(self.dialogs.clone())
            .children(self.menu.map(|(page, pos)| {
                let row = |id: &'static str, glyph: &'static str, label: &'static str| {
                    crate::ui::menu_row(id, SharedString::from(id)).child(crate::ui::menu_glyph(glyph, 16., SharedString::from(id))).child(crate::ui::menu_label(label, SharedString::from(id), gpui::white()))
                };
                let has_sel = self.sel.is_some();
                let mut menu = crate::ui::popover().id("pdf-menu").occlude().w(px(190.)).p(px(5.)).on_mouse_down_out(cx.listener(|v, _, _, cx| {
                    v.menu = None;
                    cx.notify();
                }));
                if has_sel {
                    menu = menu
                        .child(row("pdf-m-copy", "copy", crate::settings::tr("复制", "Copy")).on_click(cx.listener(|v, _, _, cx| {
                            v.menu = None;
                            if let Some(t) = v.selected_text() {
                                crate::clipboard::write_text(t, cx);
                            }
                            cx.notify();
                        })))
                        .child(row("pdf-m-hi", "highlight", crate::settings::tr("高亮", "Highlight")).on_click(cx.listener(|v, _, _, cx| {
                            v.menu = None;
                            v.add_highlight(cx);
                        })))
                        .child(row("pdf-m-under", "text_underline", crate::settings::tr("下划线", "Underline")).on_click(cx.listener(|v, _, _, cx| {
                            v.menu=None;v.add_markup(true,cx);
                        })));
                }
                deferred(
                    anchored()
                        .position(pos)
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            menu.child(row("pdf-m-all", "select_all_on", crate::settings::tr("全选", "Select All")).on_click(cx.listener(|v, _, _, cx| {
                                v.menu = None;
                                v.select_all(cx);
                            })))
                            .child(row("pdf-m-rot", "arrow_rotate_clockwise", crate::settings::tr("旋转页面", "Rotate Page")).on_click(cx.listener(move |v, _, _, cx| {
                                v.menu = None;
                                v.rotate_page(page, cx);
                            })))
                            .child(row("pdf-m-del", "delete", crate::settings::tr("删除页面", "Delete Page")).on_click(cx.listener(move |v, _, _, cx| {
                                v.menu = None;
                                v.delete_page(page, cx);
                            })))
                            .children((!self.preview).then(|| {
                                div().flex_col()
                                    .child(row("pdf-m-extract", "save", crate::settings::tr("提取所选页…", "Extract Pages…")).on_click(cx.listener(move |v, _, window, cx| {
                                        v.menu = None;
                                        v.extract_pdf(page, window, cx);
                                    })))
                                    .child(row("pdf-m-split", "cut", crate::settings::tr("拆分 PDF", "Split PDF")).on_click(cx.listener(move |v, _, window, cx| {
                                        v.menu = None;
                                        v.split_pdf(window, cx);
                                    })))
                                    .child(row("pdf-m-merge", "document_pdf", crate::settings::tr("合并 PDF…", "Merge PDF…")).on_click(cx.listener(move |v, _, window, cx| {
                                        v.menu = None;
                                        v.merge_pdf(window, cx);
                                    })))
                            })),
                        ),
                )
                .with_priority(2)
                .into_any_element()
            }))
            .children(self.choice_menu(cx))
            .into_any_element()
    }
}

fn most_visible_page(heights: impl Iterator<Item=f32>,top:f32,height:f32) -> usize {
    let (mut y,mut best,mut shown,mut last)=(GAP,0,0.,0);
    for (i,h) in heights.enumerate() {
        let overlap=((y+h).min(top+height.max(1.))-y.max(top)).max(0.);
        if overlap>shown { shown=overlap; best=i; } last=i; y+=h+GAP;
    }
    if shown==0. && top>=y { last } else { best }
}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

type C = Cmd<PdfView>;

fn ribbon() -> Ribbon<PdfView> {
    let home = tab("pdf-home", "开始", "Home", vec![
        group("导航", "Navigate", "document_one_page", vec![
            Ctl::Big(C::new("pdf-prev", "上一页", "Previous page", "chevron_up", |v, _, cx| { let c = v.current(); v.go(c.saturating_sub(1), cx) })),
            Ctl::Big(C::new("pdf-next", "下一页", "Next page", "chevron_down", |v, _, cx| { let c = v.current(); v.go(c + 1, cx) })),
            Ctl::Col(vec![
                Ctl::Small(C::new("pdf-first", "首页", "First page", "arrow_undo", |v, _, cx| v.go(0, cx))),
                Ctl::Small(C::new("pdf-last", "末页", "Last page", "arrow_redo", |v, _, cx| v.go(usize::MAX, cx))),
            ]),
        ]),
        group("缩放", "Zoom", "zoom_in", vec![
            Ctl::Big(C::new("pdf-zoom-in", "放大", "Zoom in", "zoom_in", |v, _, cx| v.set_zoom(v.zoom * 1.2, cx))),
            Ctl::Big(C::new("pdf-zoom-out", "缩小", "Zoom out", "zoom_out", |v, _, cx| v.set_zoom(v.zoom / 1.2, cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("pdf-actual", "实际大小", "Actual size", "page_fit", |v, _, cx| v.set_zoom(1., cx))),
                Ctl::Small(C::new("pdf-fit", "适合宽度", "Fit width", "document_one_page", |v, _, cx| v.fit(cx))),
            ]),
        ]),
        group("查找", "Find", "search", vec![Ctl::Big(C::new("pdf-find", "查找", "Find", "search", |v, w, cx| v.open_find(w, cx)).keys("⌘F"))]),
        group("显示", "Show", "panel_left", vec![
            Ctl::Big(C::new("pdf-thumbs", "缩略图", "Thumbnails", "panel_left", |v, _, cx| {v.thumbs = !v.thumbs;v.outline_open=false;cx.notify();}).on(|v|v.thumbs&&!v.outline_open)),
            Ctl::Big(C::new("pdf-outline", "目录", "Outline", "book_open", |v, _, cx| {v.outline_open = !v.outline_open;cx.notify();}).on(|v|v.outline_open)),
        ]),
        group("打印", "Print", "print", vec![
            Ctl::Big(C::new("pdf-print-preview", "打印预览", "Print preview", "print", |_, _, cx| cx.emit(DocViewEvent::PrintPreview)).keys("⌘P")),
        ]),
    ]);
    let review=tab("pdf-review","批注","Annotate",vec![
        group("文字批注","Text markup","highlight",vec![
            Ctl::Big(C::new("pdf-highlight","高亮","Highlight","highlight",|v,_,cx|v.add_highlight(cx))),
            Ctl::Big(C::new("pdf-underline","下划线","Underline","text_underline",|v,_,cx|v.add_markup(true,cx))),
        ]),
        group("添加","Add","comment",vec![
            Ctl::Big(C::new("pdf-note","便签","Note","comment",|v,_,cx|v.set_tool(Tool::Note,cx)).on(|v|v.tool==Tool::Note)),
            Ctl::Big(C::new("pdf-ink","手绘","Ink","pen",|v,_,cx|v.set_tool(Tool::Ink,cx)).on(|v|v.tool==Tool::Ink)),
            Ctl::Big(C::new("pdf-select","选择","Select","select_all_on",|v,_,cx|v.set_tool(Tool::Select,cx)).on(|v|v.tool==Tool::Select)),
        ]),
        group("管理","Manage","panel_left",vec![Ctl::Big(C::new("pdf-annotations","批注窗格","Annotations","panel_left",|v,_,cx|{v.annotations_open = !v.annotations_open;cx.notify();}).on(|v|v.annotations_open))]),
        group("历史","History","arrow_undo",vec![
            Ctl::Big(C::new("pdf-undo","撤销","Undo","arrow_undo",|v,_,cx|v.history(false,cx)).enabled(|v|!v.undo.is_empty()).keys("⌘Z")),
            Ctl::Big(C::new("pdf-redo","重做","Redo","arrow_redo",|v,_,cx|v.history(true,cx)).enabled(|v|!v.redo.is_empty()).keys("⇧⌘Z")),
        ]),
    ]);
    Ribbon { family: Family::Pdf, tabs: vec![home,review], file: Rc::new(|_v: &mut PdfView, _, _, cx| cx.emit(DocViewEvent::Backstage)), state: |v| &mut v.ribbon }
}

#[cfg(test)]
mod tests {
    use super::most_visible_page;
    #[test]
    fn pdf_hit_testing_uses_viewport_and_single_scroll_offset() {
        use super::{page_at,GAP};
        let pages=[(2,600.,800.),(0,600.,800.)];
        assert_eq!(page_at(pages,(400.,300.),-450.,1.,1000.),Some((2,200.,750.-GAP)));
        assert_eq!(page_at(pages,(400.,300.),-900.,1.,1000.),Some((0,200.,400.-2.*GAP)));
        assert_eq!(page_at(pages,(400.,300.),-450.,2.,1400.),Some((2,150.,(750.-GAP)/2.)));
    }
    #[test]
    fn pdf_selection_follows_reordered_pages() {
        use super::{Sel,ordered_selection,selection_after};
        let (s,a,c)=ordered_selection(&[2,0,1],Sel {a:(1,8),c:(2,3),word:false}).unwrap();
        assert_eq!((s.a,s.c,a,c),((2,3),(1,8),0,2));
        let (s,_,_)=ordered_selection(&[2,0,1],Sel {a:(0,8),c:(0,3),word:true}).unwrap();
        assert_eq!((s.a,s.c),((0,3),(0,8)));
        assert!(!selection_after(&[2,0,1],(1,8),(2,3)));
        assert!(selection_after(&[2,0,1],(2,3),(1,8)));
    }
    #[test]
    fn pdf_current_page_tracks_visible_area_not_previous_page_sliver() {
        assert_eq!(most_visible_page([800.,600.].into_iter(),760.,500.),1);
        assert_eq!(most_visible_page([800.,600.].into_iter(),0.,500.),0);
        assert_eq!(most_visible_page([800.,600.].into_iter(),9000.,500.),1);
        assert_eq!(most_visible_page([].into_iter(),0.,500.),0);
    }
}
