//! PDF: a reader with continuous pages, a thumbnail rail and zoom. Pages are
//! rasterised on background threads at the screen's pixel density and cached
//! per zoom level; only pages near the viewport are rendered.

use crate::fluent;
use crate::input::{TextField, TextFieldEvent};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use crate::ribbon::{Cmd, Ctl, Ribbon, group, tab};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::Family;
use pureoffice_pdf::{Anno, Char, Hit, PageEdit, Pdf};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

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

pub struct PdfView {
    pdf: Option<Pdf>,
    path: Option<PathBuf>,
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
    pub ribbon: crate::ribbon::RibbonState,
    note: Option<SharedString>,
    /// 查找 bar: the field, the query the hits belong to, the hits, and the current one.
    find: Option<Entity<TextField>>,
    query: String,
    hits: Vec<Hit>,
    hit: usize,
    /// Text of the pages touched by selections, by page (rotated to view).
    chars: HashMap<usize, Rc<Vec<Char>>>,
    /// The selection: anchor and cursor across pages.
    sel: Option<Sel>,
    dragging: bool,
    /// The context menu: its page and window position, while open.
    menu: Option<(usize, Point<Pixels>)>,
    /// Highlight annotations per page (loaded + pending), in view space.
    annots: HashMap<usize, Vec<Anno>>,
    /// Highlights added this session, in view space, waiting for save.
    new_annots: HashMap<usize, Vec<(f32, f32, f32, f32)>>,
    /// View rotation per page, degrees (0/90/180/270), unwritten so far.
    rot: HashMap<usize, i32>,
    /// Pages removed from the view, waiting for save.
    gone: HashSet<usize>,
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
    /// pages dropped, rotated pages' sizes swapped.
    fn vis(&self) -> Vec<(usize, f32, f32)> {
        let Some(pdf) = &self.pdf else { return vec![] };
        pdf.pages
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.gone.contains(i))
            .map(|(i, &(w, h))| if self.rot_of(i) % 180 == 0 { (i, w, h) } else { (i, h, w) })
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
        let y = f32::from(p.y - o.y) - f32::from(self.scroll.offset().y);
        let (mut top, mut best) = (GAP, None);
        for (i, w, h) in self.vis() {
            let ph = h * self.zoom;
            // Past this page's bottom? Stop: `best` already holds the page the
            // point is on (or the nearest one above it).
            if y < top - GAP / 2. {
                break;
            }
            let left = (self.pane_w - w * self.zoom) / 2.;
            best = Some((i, (f32::from(p.x - o.x) - left) / self.zoom, (y - top) / self.zoom));
            top += ph + GAP;
        }
        best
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
                        *c = Char { text: std::mem::take(&mut c.text), x, y, w: cw, h: ch };
                    }
                    cs.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal).then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal)));
                }
                Rc::new(cs)
            })
            .clone()
    }

    /// The selection's char range on one page: the overlap between the
    /// anchor→cursor span and that page, or None.
    fn sel_range(&self, page: usize) -> Option<(usize, usize)> {
        let s = self.sel?;
        let (a, c) = if (s.a.0, s.a.1) <= (s.c.0, s.c.1) { (s.a, s.c) } else { (s.c, s.a) };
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
        } else if page > a.0 && page < c.0 {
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
        let (lo, hi) = if s.a.0 <= s.c.0 { (s.a.0, s.c.0) } else { (s.c.0, s.a.0) };
        p > lo && p < hi
    }

    /// ⌘A: first char of the first page through the last of the last.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        let vis = self.vis();
        let Some(&(first, _, _)) = vis.first() else { return };
        let last = vis.last().unwrap().0;
        // Cross-page selections paint every page between anchor and cursor,
        // so their chars must all load.
        for (p, _, _) in vis.iter().filter(|(p, _, _)| *p >= first && *p <= last) {
            self.page_chars(*p);
        }
        let (Some(a), Some(b)) = (self.chars.get(&first).and_then(|c| (!c.is_empty()).then_some(0)), self.chars.get(&last).and_then(|c| c.len().checked_sub(1))) else { return };
        self.sel = Some(Sel { a: (first, a), c: (last, b), word: false });
        cx.notify();
    }

    /// The selection as pending highlight rects (line boxes in view space).
    fn add_highlight(&mut self, cx: &mut Context<Self>) {
        let mut added = false;
        for (p, _, _) in self.vis() {
            if !self.sel_spans(p) && self.sel_range(p).is_none() {
                continue;
            }
            let chars = self.page_chars(p);
            let Some((a, b)) = self.sel_range(p) else { continue };
            let Some(run) = chars.get(a..=b) else { continue };
            self.new_annots.entry(p).or_default().extend(pureoffice_pdf::line_rects(run));
            self.annots.entry(p).or_default().push(Anno { rects: pureoffice_pdf::line_rects(run) });
            added = true;
        }
        if added {
            self.changed = true;
            cx.emit(DocViewEvent::Changed);
        }
        cx.notify();
    }

    /// Rotate page `i` 90° clockwise in the view; written back on save.
    fn rotate_page(&mut self, i: usize, cx: &mut Context<Self>) {
        let old = self.rot_of(i);
        let (w, h) = self.vis().iter().find(|(p, _, _)| *p == i).map(|&(_, w, h)| (w, h)).unwrap_or_default();
        *self.rot.entry(i).or_default() = (old + 90) % 360;
        self.cache.retain(|k, _| k.0 != i);
        self.chars.remove(&i);
        // Annotations rotate with the page content.
        let map = |r: (f32, f32, f32, f32)| Self::rot_rect(r, 90, w, h);
        if let Some(as_) = self.annots.get_mut(&i) {
            for a in as_ {
                a.rects = a.rects.iter().map(|&r| map(r)).collect();
            }
        }
        if let Some(rs) = self.new_annots.get_mut(&i) {
            for r in rs.iter_mut() {
                *r = map(*r);
            }
        }
        self.sel = None;
        self.changed = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    /// Remove page `i` from the view; its entry leaves the page tree on save.
    fn delete_page(&mut self, i: usize, cx: &mut Context<Self>) {
        self.gone.insert(i);
        self.sel = None;
        self.changed = true;
        cx.emit(DocViewEvent::Changed);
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
                let annots = rects.iter().map(|&r| Self::rot_rect(r, inv, w, h)).collect();
                edits.push((*i, PageEdit { annots, rotate: None }));
            }
            for (&i, &d) in &self.rot {
                let rotate = (pdf.rotate(i) + d) % 360;
                if let Some(e) = edits.iter_mut().find(|e| e.0 == i) {
                    e.1.rotate = Some(rotate);
                } else {
                    edits.push((i, PageEdit { annots: vec![], rotate: Some(rotate) }));
                }
            }
        }
        (edits, self.gone.clone())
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
            self.scroll.set_offset(point(px(0.), px(-y.max(0.))));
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

    /// The visible page at the top of the viewport (0-based among visible).
    pub fn current(&self) -> usize {
        let y = -f32::from(self.scroll.offset().y);
        let mut acc = GAP;
        let mut cur = 0;
        for (vix, (_, _, h)) in self.vis().iter().enumerate() {
            acc += h * self.zoom + GAP;
            if acc > y + 40. {
                return vix;
            }
            cur = vix;
        }
        cur
    }

    /// Harness-only scroll nudge (devtools `pdf-scroll`), clamped to the
    /// document's last page so it can't overscroll into blank space.
    #[cfg(feature = "devtools")]
    pub fn harness_scroll(&mut self, dy: f32, cx: &mut Context<Self>) {
        let off = f32::from(self.scroll.offset().y);
        let max = self.vis().iter().map(|(_, _, h)| h * self.zoom + GAP).sum::<f32>() + GAP - 600.;
        self.scroll.set_offset(point(px(0.), px((off + dy).clamp(-max.max(0.), 0.))));
        cx.notify();
    }

    /// Harness-only selection seed (devtools `pdf-select`).
    #[cfg(feature = "devtools")]
    pub fn harness_select(&mut self, a_page: usize, a_char: usize, c_page: usize, c_char: usize, cx: &mut Context<Self>) {
        self.sel = Some(Sel { a: (a_page, a_char), c: (c_page, c_char), word: false });
        cx.notify();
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
        let task = cx.background_executor().spawn(async move { pdf.render(ix, scale) });
        cx.spawn_in(window, async move |this, cx| {
            let bm = task.await;
            this.update(cx, |v, cx| {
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

impl DocView for PdfView {
    const FAMILY: Family = Family::Pdf;

    fn open(open: &DocOpen, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (pdf, path, title, note) = match open {
            DocOpen::File(p) => {
                let title = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| Pdf::open(b).map_err(|e| e.to_string())) {
                    Ok(pdf) => (Some(pdf), Some(p.clone()), title, None),
                    Err(e) => (None, Some(p.clone()), title, Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into())),
                }
            }
            // 打印预览: in-memory bytes, no file to bind to.
            DocOpen::Preview { title, bytes } => match Pdf::open(bytes.clone()) {
                Ok(pdf) => (Some(pdf), None, title.clone(), None),
                Err(e) => (None, None, title.clone(), Some(crate::localized_format!("无法预览：{}", "Cannot preview: {}", e).into())),
            },
            _ => (None, None, "PDF".into(), None),
        };
        let preview = matches!(open, DocOpen::Preview { .. });
        // `annots()` already maps to rendered (post-/Rotate) space, so the
        // view frame only differs by `self.rot` deltas — zero at open.
        let annots: HashMap<usize, Vec<Anno>> = pdf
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
        PdfView { pdf, path, title, focus: cx.focus_handle(), zoom: 1., fit_width: true, thumbs: !preview, scroll: ScrollHandle::new(), pane_w: 800., cache: HashMap::new(), pending: HashSet::new(), ribbon: Default::default(), note, find: None, query: String::new(), hits: vec![], hit: 0, chars: HashMap::new(), sel: None, dragging: false, menu: None, annots, new_annots: HashMap::new(), rot: HashMap::new(), gone: HashSet::new(), changed: false, origin: Rc::new(std::cell::Cell::new(point(px(0.), px(0.)))), preview, _subs: vec![] }
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.title.clone().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        self.changed
    }

    /// Annotations, rotations and deletions append one incremental update to
    /// the file (or to the 另存为 target). Read-only files keep the copy.
    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if as_copy || self.path.is_none() {
            let src = self.path.clone();
            let edits = self.pdf.as_ref().map(|_| self.edits());
            let pdf = self.pdf.clone();
            let rx = crate::transfer::save_path(&self.title, cx);
            cx.spawn_in(window, async move |_, _| {
                if let Some(to) = rx.await {
                    match (&pdf, edits) {
                        (Some(pdf), Some((e, g))) => {
                            let out = pdf.update(&e, &g).unwrap_or_else(|| pdf.bytes().to_vec());
                            let _ = std::fs::write(&to, out);
                        }
                        // Unopenable source still copies byte-for-byte.
                        _ => {
                            if let Some(src) = src {
                                let _ = std::fs::copy(&src, &to);
                            }
                        }
                    }
                }
            })
            .detach();
            return;
        }
        let (Some(path), Some(pdf)) = (self.path.clone(), self.pdf.clone()) else { return };
        if !self.changed {
            return;
        }
        let (edits, gone) = self.edits();
        let Some(out) = pdf.update(&edits, &gone) else {
            self.note = Some(crate::settings::tr("这个 PDF 的结构不支持写回修改，请另存。", "This PDF's structure does not allow edits in place; use Save As.").into());
            cx.notify();
            return;
        };
        if std::fs::write(&path, &out).is_ok() && let Ok(fresh) = Pdf::open(out) {
                self.pdf = Some(fresh);
                self.cache.clear();
                self.chars.clear();
                self.new_annots.clear();
                self.rot.clear();
                self.gone.clear();
                self.annots = self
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
                self.sel = None;
                self.changed = false;
                cx.emit(DocViewEvent::Saved);
        }
        cx.notify();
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
        let pdf = self.pdf.as_ref()?;
        if self.new_annots.is_empty() && self.rot.is_empty() && self.gone.is_empty() {
            return Some(pdf.bytes().to_vec());
        }
        let (e, g) = self.edits();
        Some(pdf.update(&e, &g).unwrap_or_else(|| pdf.bytes().to_vec()))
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
        let vp = window.viewport_size();
        self.pane_w = f32::from(vp.width) - if self.thumbs { RAIL_W } else { 0. };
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
                let z = self.zoom;
                self.annots
                    .get(&i)
                    .map(|as_| {
                        as_.iter()
                            .flat_map(|a| a.rects.iter())
                            .map(|&(x, y, w, hh)| div().absolute().left(px(x * z)).top(px(y * z)).w(px(w * z)).h(px(hh * z)).bg(hsla(0.13, 1., 0.55, 0.35)).into_any_element())
                            .collect()
                    })
                    .unwrap_or_default()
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
                    .children(anno_marks)
                    .children(sel_marks)
                    .children(marks),
            );
            y += phh + GAP;
        }
        let body = div()
            .id("pdf-pages")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(hex(0xE6E6E6))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(|v, ev: &MouseDownEvent, window, cx| {
                window.focus(&v.focus);
                v.dragging = false;
                v.menu = None;
                v.sel = None;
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
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, window, cx| {
                if !v.dragging || ev.pressed_button != Some(MouseButton::Left) {
                    v.dragging = false;
                    return;
                }
                let Some(s) = v.sel else { return };
                // Autoscroll near the viewport's top / bottom edges.
                let o = v.origin.get();
                let py = f32::from(ev.position.y - o.y);
                let h = f32::from(window.viewport_size().height);
                let off = f32::from(v.scroll.offset().y);
                if py < 60. {
                    v.scroll.set_offset(point(px(0.), px((off + (60. - py)).min(0.))));
                } else if py > h - 60. {
                    v.scroll.set_offset(point(px(0.), px(off - (py - (h - 60.)))));
                }
                if let Some((p, x, y)) = v.locate(ev.position) {
                    let chars = v.page_chars(p);
                    if let Some(i) = pureoffice_pdf::nearest(&chars, x, y) {
                        // Word selections extend to word edges.
                        let i = if s.word { pureoffice_pdf::word_at(&chars, i).map(|(a, b)| if p > s.a.0 || (p == s.a.0 && i >= s.a.1) { b } else { a }).unwrap_or(i) } else { i };
                        v.sel = Some(Sel { c: (p, i), ..s });
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| v.dragging = false))
            .child(canvas({ let o = self.origin.clone(); move |b, _, _| o.set(b.origin) }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .child(div().w_full().py(px(GAP)).flex().flex_col().items_center().gap(px(GAP)).children(pages));
        let current = self.current();
        let rail = self.thumbs.then(|| {
            let thumbs: Vec<AnyElement> = vis
                .iter()
                .enumerate()
                .map(|(vix, &(i, w, ph))| {
                    let s = THUMB_W / w.max(1.);
                    if !self.cache.contains_key(&(i, THUMB_KEY)) && i < 400 {
                        self.request(i, THUMB_KEY, s * dpr, window, cx);
                    }
                    let image = self.cache.get(&(i, THUMB_KEY)).cloned();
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
                        .on_click(cx.listener(move |v, _, _, cx| v.go(vix, cx)))
                        .child(div().w(px(THUMB_W)).h(px(ph * s)).bg(gpui::white()).border_1().border_color(if vix == current { fluent::accent(Family::Pdf) } else { fluent::divider() }).children(image.map(|im| img(ImageSource::Render(im)).size_full())))
                        .child(div().text_size(px(11.)).text_color(fluent::text_secondary()).child((vix + 1).to_string()))
                        .into_any_element()
                })
                .collect();
            div().id("pdf-rail").w(px(RAIL_W)).h_full().flex_none().overflow_y_scroll().bg(fluent::window_bg()).border_r_1().border_color(fluent::divider()).py(px(8.)).flex().flex_col().items_center().children(thumbs)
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
        let content = div().flex_1().min_w_0().h_full().flex().flex_col().children(bar).child(body);
        div()
            .size_full()
            .flex()
            .track_focus(&self.focus)
            .key_context("Pdf")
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
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, _, cx| match ev.keystroke.key.as_str() {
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
                        cx.notify();
                    }
                }
                _ => {}
            }))
            .children(rail)
            .child(content)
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
                            }))),
                        ),
                )
                .with_priority(2)
                .into_any_element()
            }))
            .into_any_element()
    }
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
        group("显示", "Show", "panel_left", vec![Ctl::Big(C::new("pdf-thumbs", "缩略图", "Thumbnails", "panel_left", |v, _, cx| { v.thumbs = !v.thumbs; cx.notify() }).on(|v| v.thumbs))]),
        group("打印", "Print", "print", vec![
            Ctl::Big(C::new("pdf-print-preview", "打印预览", "Print preview", "print", |_, _, cx| cx.emit(DocViewEvent::PrintPreview)).keys("⌘P")),
        ]),
    ]);
    Ribbon { family: Family::Pdf, tabs: vec![home], file: Rc::new(|_v: &mut PdfView, _, _, cx| cx.emit(DocViewEvent::Backstage)), state: |v| &mut v.ribbon }
}
