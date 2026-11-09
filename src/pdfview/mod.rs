//! PDF: a reader with continuous pages, a thumbnail rail and zoom. Pages are
//! rasterised on background threads at the screen's pixel density and cached
//! per zoom level; only pages near the viewport are rendered.

use crate::fluent;
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use crate::ribbon::{Cmd, Ctl, Ribbon, group, tab};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::Family;
use pureoffice_pdf::Pdf;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

const GAP: f32 = 16.;
const THUMB_W: f32 = 120.;
const RAIL_W: f32 = 168.;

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
}

impl PdfView {
    fn y_of(&self, ix: usize) -> f32 {
        let pdf = self.pdf.as_ref().map(|p| &p.pages[..]).unwrap_or(&[]);
        pdf.iter().take(ix).map(|p| p.1 * self.zoom + GAP).sum::<f32>() + GAP
    }

    /// The page at the top of the viewport (0-based).
    pub fn current(&self) -> usize {
        let y = -f32::from(self.scroll.offset().y);
        let Some(pdf) = &self.pdf else { return 0 };
        let mut acc = GAP;
        for (i, p) in pdf.pages.iter().enumerate() {
            acc += p.1 * self.zoom + GAP;
            if acc > y + 40. {
                return i;
            }
        }
        pdf.len().saturating_sub(1)
    }

    pub fn go(&mut self, ix: usize, cx: &mut Context<Self>) {
        let n = self.pdf.as_ref().map(|p| p.len()).unwrap_or(0);
        let ix = ix.min(n.saturating_sub(1));
        let y = self.y_of(ix) - GAP;
        self.scroll.set_offset(point(px(0.), px(-y)));
        cx.notify();
    }

    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        let page = self.current();
        self.fit_width = false;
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
            _ => (None, None, "PDF".into(), None),
        };
        PdfView { pdf, path, title, focus: cx.focus_handle(), zoom: 1., fit_width: true, thumbs: true, scroll: ScrollHandle::new(), pane_w: 800., cache: HashMap::new(), pending: HashSet::new(), ribbon: Default::default(), note }
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.title.clone().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        false
    }

    /// A reader has nothing to save; 另存为 copies the file.
    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(src) = self.path.clone().filter(|_| as_copy) else { return };
        let rx = crate::transfer::save_path(&self.title, cx);
        cx.spawn_in(window, async move |_, _| {
            if let Some(to) = rx.await {
                let _ = std::fs::copy(&src, to);
            }
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, _window: &mut Window, cx: &mut Context<Self>) {
        match command {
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
        Some(crate::ribbon::render(&ribbon(), self, window, cx))
    }

    fn backup_ext(&self) -> &'static str {
        "pdf"
    }

    fn status_items(&self, _cx: &App) -> Vec<SharedString> {
        let mut v: Vec<SharedString> = self.note.iter().cloned().collect();
        if let Some(p) = &self.pdf {
            v.push(crate::localized_format!("第 {} 页，共 {} 页", "Page {} of {}", self.current() + 1, p.len()).into());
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
        let Some(pdf) = self.pdf.clone() else {
            return div().size_full().flex().items_center().justify_center().bg(fluent::window_bg()).text_color(fluent::text_secondary()).child(self.note.clone().unwrap_or_default()).into_any_element();
        };
        let vp = window.viewport_size();
        self.pane_w = f32::from(vp.width) - if self.thumbs { RAIL_W } else { 0. };
        if self.fit_width {
            let widest = pdf.pages.iter().map(|p| p.0).fold(1., f32::max);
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
        for (i, &(w, ph)) in pdf.pages.iter().enumerate() {
            let (pw, phh) = (w * self.zoom, ph * self.zoom);
            let near = y + phh > top - h && y < top + 2. * h;
            if near && !self.cache.contains_key(&(i, key)) {
                self.request(i, key, scale, window, cx);
            }
            let image = near.then(|| self.cache.get(&(i, key)).cloned()).flatten();
            pages.push(
                div()
                    .w(px(pw))
                    .h(px(phh))
                    .flex_none()
                    .bg(gpui::white())
                    .shadow_md()
                    .children(image.map(|im| img(ImageSource::Render(im)).size_full())),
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
            .child(div().w_full().py(px(GAP)).flex().flex_col().items_center().gap(px(GAP)).children(pages));
        let current = self.current();
        let rail = self.thumbs.then(|| {
            let thumbs: Vec<AnyElement> = pdf
                .pages
                .iter()
                .enumerate()
                .map(|(i, &(w, ph))| {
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
                        .when(i == current, |d| d.bg(fluent::accent_soft(Family::Pdf)))
                        .hover(|d| d.bg(fluent::hover()))
                        .on_click(cx.listener(move |v, _, _, cx| v.go(i, cx)))
                        .child(div().w(px(THUMB_W)).h(px(ph * s)).bg(gpui::white()).border_1().border_color(if i == current { fluent::accent(Family::Pdf) } else { fluent::divider() }).children(image.map(|im| img(ImageSource::Render(im)).size_full())))
                        .child(div().text_size(px(11.)).text_color(fluent::text_secondary()).child((i + 1).to_string()))
                        .into_any_element()
                })
                .collect();
            div().id("pdf-rail").w(px(RAIL_W)).h_full().flex_none().overflow_y_scroll().bg(fluent::window_bg()).border_r_1().border_color(fluent::divider()).py(px(8.)).flex().flex_col().items_center().children(thumbs)
        });
        div()
            .size_full()
            .flex()
            .track_focus(&self.focus)
            .key_context("Pdf")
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
                _ => {}
            }))
            .children(rail)
            .child(body)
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
        group("显示", "Show", "panel_left", vec![Ctl::Big(C::new("pdf-thumbs", "缩略图", "Thumbnails", "panel_left", |v, _, cx| { v.thumbs = !v.thumbs; cx.notify() }).on(|v| v.thumbs))]),
    ]);
    Ribbon { family: Family::Pdf, tabs: vec![home], file: Rc::new(|_v: &mut PdfView, _, _, cx| cx.emit(DocViewEvent::Backstage)), state: |v| &mut v.ribbon }
}
