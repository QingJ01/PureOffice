//! 演示: the presentation editor. A thumbnail rail, the slide canvas with
//! select / move / resize / edit-text, and 放映 (full-screen slideshow).
//! Shapes are drawn from `pureoffice_slides`' model; saving goes back into
//! the original package.

mod draw;
mod ribbon;

use crate::fluent;
use crate::input::{TextField, TextFieldEvent};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use gpui::*;
use pureoffice_opc::Family;
use pureoffice_slides::{Kind, Para, Presentation, Run, Shape, Slide, TextBody};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

const RAIL_W: f32 = 200.;
const THUMB_W: f32 = 160.;
const HANDLE: f32 = 8.;
/// 备注栏 height.
const NOTES_H: f32 = 96.;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Move { start: Point<Pixels>, orig: (i64, i64) },
    Resize { start: Point<Pixels>, orig: (i64, i64) },
}

pub struct SlidesView {
    pub pres: Presentation,
    pub current: usize,
    pub selected: Option<usize>,
    path: Option<PathBuf>,
    title: String,
    pub dirty: bool,
    focus: FocusHandle,
    field: Entity<TextField>,
    editing: bool,
    drag: Option<Drag>,
    /// px per EMU on the canvas, from the last frame.
    scale: f32,
    images: HashMap<String, Option<Arc<RenderImage>>>,
    undo: Vec<Vec<Slide>>,
    redo: Vec<Vec<Slide>>,
    pub show: Option<usize>,
    pub ribbon: crate::ribbon::RibbonState,
    note: Option<SharedString>,
    /// The colors the 填充 / 轮廓 / 字体颜色 faces apply.
    pub last_fill: u32,
    pub last_line: u32,
    pub last_font_color: u32,
    /// 备注栏 under the canvas, and the slide its text belongs to.
    notes: Entity<TextField>,
    notes_for: Option<usize>,
    _subs: Vec<Subscription>,
}

impl SlidesView {
    fn build(pres: Presentation, path: Option<PathBuf>, title: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", cx);
            f.multiline = true;
            f.wrap = true;
            f
        });
        let subs = vec![cx.subscribe_in(&field, window, |v: &mut Self, _, ev: &TextFieldEvent, window, cx| {
            if matches!(ev, TextFieldEvent::Cancel) {
                v.end_edit(window, cx);
            }
        })];
        let notes = cx.new(|cx| {
            let mut f = TextField::new(crate::settings::tr("单击此处添加备注", "Click to add notes"), cx);
            f.multiline = true;
            f.wrap = true;
            f.size = 13.;
            f
        });
        let mut subs = subs;
        subs.push(cx.subscribe_in(&notes, window, |v: &mut Self, f, ev: &TextFieldEvent, _, cx| {
            if matches!(ev, TextFieldEvent::Changed)
                && let Some(i) = v.notes_for
                && let Some(s) = v.pres.slides.get_mut(i)
            {
                s.notes = f.read(cx).text.clone();
                s.notes_dirty = true;
                v.dirty = true;
                cx.emit(DocViewEvent::Changed);
            }
        }));
        SlidesView { pres, current: 0, selected: None, path, title, dirty: false, focus: cx.focus_handle(), field, editing: false, drag: None, scale: 0.0001, images: HashMap::new(), undo: vec![], redo: vec![], show: None, ribbon: Default::default(), note: None, last_fill: 0x4472C4, last_line: 0x000000, last_font_color: 0xC00000, notes, notes_for: None, _subs: subs }
    }

    /// Record the slides before a change (撤销).
    pub fn checkpoint(&mut self) {
        self.undo.push(self.pres.slides.clone());
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn changed(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.pres.slides.get_mut(self.current) {
            s.dirty = true;
        }
        self.dirty = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.pres.slides, prev));
            self.after_history(cx);
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.pres.slides, next));
            self.after_history(cx);
        }
    }

    fn after_history(&mut self, cx: &mut Context<Self>) {
        for s in &mut self.pres.slides {
            s.dirty = true;
            s.notes_dirty = true;
        }
        self.notes_for = None;
        self.current = self.current.min(self.pres.slides.len() - 1);
        self.selected = None;
        self.dirty = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    fn shape_mut(&mut self) -> Option<&mut Shape> {
        let i = self.selected?;
        self.pres.slides.get_mut(self.current)?.shapes.get_mut(i)
    }

    pub fn image(&mut self, part: &str) -> Option<Arc<RenderImage>> {
        if !self.images.contains_key(part) {
            let img = self.pres.media(part).and_then(|b| image::load_from_memory(b).ok()).map(|i| {
                let mut buf = i.into_rgba8();
                for p in buf.pixels_mut() {
                    p.0.swap(0, 2);
                }
                Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
            });
            self.images.insert(part.to_string(), img);
        }
        self.images.get(part).cloned().flatten()
    }

    // ---- slide commands

    pub fn new_slide(&mut self, cx: &mut Context<Self>) {
        self.checkpoint();
        self.current = self.pres.add_slide(Some(self.current), None);
        self.selected = None;
        self.changed(cx);
    }

    pub fn duplicate_slide(&mut self, cx: &mut Context<Self>) {
        self.checkpoint();
        self.current = self.pres.duplicate_slide(self.current);
        self.changed(cx);
    }

    pub fn delete_slide(&mut self, cx: &mut Context<Self>) {
        if self.pres.slides.len() > 1 {
            self.checkpoint();
            self.pres.delete_slide(self.current);
            self.current = self.current.min(self.pres.slides.len() - 1);
            self.selected = None;
            self.changed(cx);
        }
    }

    pub fn move_slide(&mut self, up: bool, cx: &mut Context<Self>) {
        let to = if up { self.current.checked_sub(1) } else { Some(self.current + 1).filter(|t| *t < self.pres.slides.len()) };
        if let Some(to) = to {
            self.checkpoint();
            self.pres.move_slide(self.current, to);
            self.current = to;
            self.changed(cx);
        }
    }

    // ---- shape commands

    pub fn insert_shape(&mut self, geom: &str, text: bool, cx: &mut Context<Self>) {
        self.checkpoint();
        let (w, h) = self.pres.size;
        let id = self.pres.next_shape_id(self.current);
        let name = if text { format!("TextBox {id}") } else { format!("Shape {id}") };
        let line = matches!(geom, "line" | "arrow");
        let (sw, sh) = if text { (w / 3, h / 10) } else if line { (w / 4, h / 6) } else { (w / 5, h / 4) };
        let mut s = Shape::new(id, &name, if line { "line" } else { geom }, ((w - sw) / 2, (h - sh) / 2, sw, sh));
        if line {
            s.line = Some((*self.pres.theme.colors.get("accent1").unwrap_or(&0x2B6CD8), 2.25));
            s.arrow = geom == "arrow";
        } else if text {
            s.text = Some(TextBody { paras: vec![Para { runs: vec![Run { text: crate::settings::tr("单击编辑文本", "Click to edit text").into(), size: Some(18.), ..Default::default() }], def_size: 18., ..Default::default() }], scale: 1., ..Default::default() });
        } else {
            s.fill = Some(*self.pres.theme.colors.get("accent1").unwrap_or(&0x2B6CD8));
            s.line = None;
            s.text = Some(TextBody { paras: vec![Para { def_size: 18., align: pureoffice_slides::Align::Center, ..Default::default() }], anchor: pureoffice_slides::Anchor::Middle, scale: 1., color: 0xFFFFFF });
        }
        let slide = &mut self.pres.slides[self.current];
        slide.shapes.push(s);
        self.selected = Some(slide.shapes.len() - 1);
        self.changed(cx);
    }

    pub fn insert_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::devtools::take_pick();
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None, extensions: Some(vec!["png".into(), "jpg".into(), "jpeg".into(), "gif".into(), "bmp".into()]) }));
        cx.spawn_in(window, async move |this, cx| {
            let path = match rx {
                Some(rx) => rx.await.ok().and_then(Result::ok).flatten().and_then(|v| v.into_iter().next()),
                None => picked.and_then(|v| v.into_iter().next()),
            };
            let Some(path) = path else { return };
            let Ok(bytes) = std::fs::read(&path) else { return };
            this.update(cx, |v, cx| {
                let (iw, ih) = image::load_from_memory(&bytes).map(|i| (i.width() as i64, i.height() as i64)).unwrap_or((4, 3));
                v.checkpoint();
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
                let (part, rid) = v.pres.add_image(v.current, bytes, &ext);
                let (w, h) = v.pres.size;
                let pw = (w / 2).min(iw * 9525);
                let ph = pw * ih / iw.max(1);
                let id = v.pres.next_shape_id(v.current);
                let mut s = Shape::new(id, &format!("Picture {id}"), "rect", ((w - pw) / 2, (h - ph) / 2, pw, ph));
                s.kind = Kind::Picture;
                s.image = Some(part);
                s.embed = Some(rid);
                let slide = &mut v.pres.slides[v.current];
                slide.shapes.push(s);
                v.selected = Some(slide.shapes.len() - 1);
                v.changed(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn delete_shape(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.selected {
            self.checkpoint();
            self.pres.slides[self.current].shapes.remove(i);
            self.selected = None;
            self.changed(cx);
        }
    }

    /// Apply `f` to every run of the selected shape (B / I / U / size / colour).
    pub fn style_runs(&mut self, f: impl Fn(&mut Run, f32), cx: &mut Context<Self>) {
        if self.shape_mut().and_then(|s| s.text.as_ref()).is_none() {
            return;
        }
        self.checkpoint();
        if let Some(s) = self.shape_mut() {
            if let Some(t) = &mut s.text {
                for p in &mut t.paras {
                    for r in &mut p.runs {
                        f(r, p.def_size);
                    }
                }
            }
            s.dirty = true;
        }
        self.changed(cx);
    }

    /// Whether every run of the selection has `get` (Ribbon toggle state).
    pub fn runs_all(&self, get: fn(&Run) -> bool) -> bool {
        let Some(t) = self.selected.and_then(|i| self.pres.slides.get(self.current)?.shapes.get(i)).and_then(|s| s.text.as_ref()) else { return false };
        let mut runs = t.paras.iter().flat_map(|p| &p.runs).peekable();
        runs.peek().is_some() && runs.all(get)
    }

    pub fn align(&mut self, a: pureoffice_slides::Align, cx: &mut Context<Self>) {
        if self.shape_mut().and_then(|s| s.text.as_ref()).is_none() {
            return;
        }
        self.checkpoint();
        if let Some(s) = self.shape_mut() {
            for p in &mut s.text.as_mut().unwrap().paras {
                p.align = a;
            }
            s.dirty = true;
        }
        self.changed(cx);
    }

    pub fn set_fill(&mut self, c: Option<u32>, cx: &mut Context<Self>) {
        if let Some(c) = c {
            self.last_fill = c;
        }
        self.restyle(move |s| s.fill = c, cx);
    }

    /// Change the selected shape's look (fill, outline, geometry, turn).
    pub fn restyle(&mut self, f: impl FnOnce(&mut Shape), cx: &mut Context<Self>) {
        if self.selected.is_none() {
            return;
        }
        self.checkpoint();
        if let Some(s) = self.shape_mut() {
            f(s);
            s.dirty = true;
            s.restyled = true;
        }
        self.changed(cx);
    }

    pub fn set_line(&mut self, c: Option<u32>, cx: &mut Context<Self>) {
        if let Some(c) = c {
            self.last_line = c;
        }
        self.restyle(move |s| s.line = c.map(|c| (c, s.line.map(|l| l.1).unwrap_or(1.))), cx);
    }

    pub fn set_line_width(&mut self, w: f32, cx: &mut Context<Self>) {
        self.restyle(move |s| s.line = Some((s.line.map(|l| l.0).unwrap_or(0), w)), cx);
    }

    pub fn rotate(&mut self, deg: f32, cx: &mut Context<Self>) {
        self.restyle(move |s| s.rot = (s.rot + deg).rem_euclid(360.), cx);
    }

    pub fn flip(&mut self, horizontal: bool, cx: &mut Context<Self>) {
        self.restyle(move |s| if horizontal { s.flip_h = !s.flip_h } else { s.flip_v = !s.flip_v }, cx);
    }

    /// 排列: move the selection in the z-order. `to`: front / forward /
    /// backward / back.
    pub fn arrange(&mut self, to: &str, cx: &mut Context<Self>) {
        let Some(i) = self.selected else { return };
        let n = self.pres.slides[self.current].shapes.len();
        let j = match to {
            "front" => n - 1,
            "forward" => (i + 1).min(n - 1),
            "backward" => i.saturating_sub(1),
            _ => 0,
        };
        if j == i {
            return;
        }
        self.checkpoint();
        let slide = &mut self.pres.slides[self.current];
        let sh = slide.shapes.remove(i);
        slide.shapes.insert(j, sh);
        slide.dirty = true;
        self.selected = Some(j);
        self.changed(cx);
    }

    /// 对齐 against the slide (one object, as PowerPoint does).
    pub fn align_shape(&mut self, how: &str, cx: &mut Context<Self>) {
        let (w, h) = self.pres.size;
        self.restyle_frame(move |s| match how {
            "left" => s.x = 0,
            "center" => s.x = (w - s.w) / 2,
            "right" => s.x = w - s.w,
            "top" => s.y = 0,
            "middle" => s.y = (h - s.h) / 2,
            _ => s.y = h - s.h,
        }, cx);
    }

    fn restyle_frame(&mut self, f: impl FnOnce(&mut Shape), cx: &mut Context<Self>) {
        if self.selected.is_none() {
            return;
        }
        self.checkpoint();
        if let Some(s) = self.shape_mut() {
            f(s);
            s.dirty = true;
        }
        self.changed(cx);
    }

    pub fn toggle_bullets(&mut self, cx: &mut Context<Self>) {
        if self.shape_mut().and_then(|s| s.text.as_ref()).is_none() {
            return;
        }
        self.checkpoint();
        if let Some(s) = self.shape_mut() {
            let t = s.text.as_mut().unwrap();
            let on = !t.paras.iter().all(|p| p.bullet);
            t.paras.iter_mut().for_each(|p| p.bullet = on);
            s.dirty = true;
        }
        self.changed(cx);
    }

    /// The first run's typeface / size, for the Ribbon boxes.
    pub fn font_value(&self) -> (String, String) {
        let s = self.selected.and_then(|i| self.pres.slides.get(self.current)?.shapes.get(i));
        let p = s.and_then(|s| s.text.as_ref()).and_then(|t| t.paras.iter().find(|p| !p.runs.is_empty()).or(t.paras.first()));
        let r = p.and_then(|p| p.runs.first());
        let font = r.and_then(|r| r.font.clone()).unwrap_or_else(|| { let f = &self.pres.theme.minor_font; if f.is_empty() { "等线".into() } else { f.clone() } });
        let size = p.map(|p| r.and_then(|r| r.size).unwrap_or(p.def_size)).map(|z| format!("{z}")).unwrap_or_default();
        (font, size)
    }

    pub fn new_slide_layout(&mut self, layout: Option<String>, cx: &mut Context<Self>) {
        self.checkpoint();
        self.current = self.pres.add_slide(Some(self.current), layout.as_deref());
        self.selected = None;
        self.changed(cx);
    }

    fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.shape_mut() else { return };
        if !matches!(s.kind, Kind::Shape) {
            return;
        }
        let text = s.text.as_ref().map(|t| t.plain()).unwrap_or_default();
        self.field.update(cx, |f, cx| {
            f.set_text(&text, cx);
            f.select_all_text(cx);
        });
        self.editing = true;
        // After the click is done: the canvas's own focus tracking would
        // otherwise take focus back from the field.
        let handle = self.field.focus_handle(cx);
        window.defer(cx, move |window, _| window.focus(&handle));
        cx.notify();
    }

    /// Put the field's lines back as paragraphs, keeping the first run's
    /// and first paragraph's formatting.
    fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            return;
        }
        self.editing = false;
        let text = self.field.read(cx).text.clone();
        let before = self.shape_mut().and_then(|s| s.text.as_ref().map(|t| t.plain())).unwrap_or_default();
        if text != before {
            self.checkpoint();
            if let Some(s) = self.shape_mut() {
                let t = s.text.get_or_insert_with(|| TextBody { scale: 1., ..Default::default() });
                let proto_p = t.paras.first().cloned().unwrap_or_default();
                let proto_r = proto_p.runs.first().cloned().unwrap_or_default();
                t.paras = text.split('\n').enumerate().map(|(i, line)| {
                    let mut p = t.paras.get(i).cloned().unwrap_or_else(|| proto_p.clone());
                    let r = p.runs.first().cloned().unwrap_or_else(|| proto_r.clone());
                    p.runs = if line.is_empty() { vec![] } else { vec![Run { text: line.to_string(), ..r }] };
                    p
                }).collect();
                s.dirty = true;
            }
            self.changed(cx);
        }
        window.focus(&self.focus);
        cx.notify();
    }

    pub fn start_show(&mut self, from: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show = Some(from.min(self.pres.slides.len() - 1));
        if !window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        window.focus(&self.focus);
        cx.notify();
    }

    fn end_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.show.take() {
            self.current = i;
        }
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let ppt = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ppt"));
        let bytes = if ppt { pureoffice_slides::ppt::export(&self.pres) } else { self.pres.save() };
        match std::fs::write(&path, bytes) {
            Ok(()) => {
                self.title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.path = Some(path);
                self.dirty = false;
                self.note = None;
                cx.emit(DocViewEvent::Saved);
            }
            Err(e) => self.note = Some(crate::localized_format!("保存失败：{}", "Save failed: {}", e).into()),
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let cmd = k.modifiers.platform || (cfg!(not(target_os = "macos")) && k.modifiers.control);
        if let Some(i) = self.show {
            let n = self.pres.slides.len();
            match k.key.as_str() {
                "escape" => self.end_show(window, cx),
                "right" | "down" | "space" | "enter" | "pagedown" => {
                    if i + 1 < n { self.show = Some(i + 1) } else { self.end_show(window, cx) }
                }
                "left" | "up" | "pageup" | "backspace" => self.show = Some(i.saturating_sub(1)),
                "home" => self.show = Some(0),
                "end" => self.show = Some(n - 1),
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.editing || self.notes.focus_handle(cx).is_focused(window) {
            return;
        }
        let nudge = 12700 * if k.modifiers.shift { 10 } else { 1 };
        match (k.key.as_str(), cmd) {
            ("backspace" | "delete", false) => self.delete_shape(cx),
            ("escape", false) => {
                self.selected = None;
                cx.notify();
            }
            ("enter" | "f2", false) if self.selected.is_some() => self.begin_edit(window, cx),
            ("z", true) if k.modifiers.shift => self.redo(cx),
            ("z", true) => self.undo(cx),
            ("y", true) => self.redo(cx),
            ("d", true) => self.duplicate_slide(cx),
            ("m", true) => self.new_slide(cx),
            ("f5", _) => self.start_show(0, window, cx),
            (dir @ ("up" | "down" | "left" | "right"), false) => {
                if self.selected.is_some() {
                    self.checkpoint();
                    if let Some(s) = self.shape_mut() {
                        match dir { "up" => s.y -= nudge, "down" => s.y += nudge, "left" => s.x -= nudge, _ => s.x += nudge }
                        s.dirty = true;
                    }
                    self.changed(cx);
                } else {
                    let n = self.pres.slides.len();
                    self.current = if matches!(dir, "up" | "left") { self.current.saturating_sub(1) } else { (self.current + 1).min(n - 1) };
                    cx.notify();
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Focusable for SlidesView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<DocViewEvent> for SlidesView {}

impl DocView for SlidesView {
    const FAMILY: Family = Family::Slides;

    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let blank = || crate::settings::tr("演示文稿1", "Presentation 1").to_string();
        match open {
            DocOpen::File(p) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(blank);
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_string();
                let read = |b: Vec<u8>| match pureoffice_opc::sniff(&b, &ext) {
                    pureoffice_opc::FileKind::Ppt | pureoffice_opc::FileKind::Dps => pureoffice_slides::ppt::import(&b).map(|p| (p, false)),
                    k => Presentation::open(&b).map(|p| (p, k == pureoffice_opc::FileKind::Ppsx)),
                };
                match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| read(b).map_err(|e| e.to_string())) {
                    Ok((pres, show)) => {
                        // .dps saves as .ppt (same format, PowerPoint's name).
                        let keep = !ext.eq_ignore_ascii_case("dps");
                        let mut v = Self::build(pres, keep.then(|| p.clone()), name, window, cx);
                        if show {
                            v.show = Some(0);
                        }
                        v
                    }
                    Err(e) => {
                        let mut v = Self::build(Presentation::new(), None, name, window, cx);
                        v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into());
                        v
                    }
                }
            }
            DocOpen::Backup(meta, bytes) => {
                let mut v = Self::build(Presentation::open(bytes).unwrap_or_default(), meta.path.clone(), meta.title.clone(), window, cx);
                v.dirty = true;
                v
            }
            _ => Self::build(Presentation::new(), None, blank(), window, cx),
        }
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.title.clone().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        self.dirty
    }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);
        if !as_copy && let Some(p) = self.path.clone() {
            return self.save_to(p, cx);
        }
        let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
        let rx = crate::transfer::save_path(&format!("{stem}.pptx"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = rx.await else { return };
            this.update(cx, |v, cx| v.save_to(path, cx)).ok();
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        if let DocCommand::ExportPdf = command {
            let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
            crate::export_pdf::save(format!("{stem}.pdf"), crate::export_pdf::slides_doc(&self.pres), window, cx);
        }
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(crate::ribbon::render(&ribbon::ribbon(), self, window, cx))
    }

    fn backup_snapshot(&self, _cx: &App) -> Option<Vec<u8>> {
        let mut p = Presentation::open(&self.pres.pkg.write()).ok()?;
        p.slides = self.pres.slides.clone();
        Some(p.save())
    }

    fn backup_ext(&self) -> &'static str {
        "pptx"
    }

    fn status_items(&self, _cx: &App) -> Vec<SharedString> {
        let mut v: Vec<SharedString> = self.note.iter().cloned().collect();
        v.push(crate::localized_format!("幻灯片 第 {} 张，共 {} 张", "Slide {} of {}", self.current + 1, self.pres.slides.len()).into());
        v
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        match self.path.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
            Some("ppt") => "PPT",
            Some("ppsx") => "PPSX",
            Some("pptm") => "PPTM",
            _ => "PPTX",
        }
    }

    fn commands(&self) -> Vec<crate::ribbon::CmdInfo> {
        ribbon::ribbon().infos()
    }

    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        ribbon::ribbon().run(id, self, window, cx)
    }
}

impl Render for SlidesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let (sw, sh) = (self.pres.size.0 as f32, self.pres.size.1 as f32);
        // Slideshow: the slide fitted to the whole window on black.
        if let Some(i) = self.show {
            let s = (f32::from(vp.width) / sw).min(f32::from(vp.height) / sh);
            let slide = draw::slide(self, i, s, false);
            let show = div()
                .size_full()
                .bg(gpui::black())
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, window, cx| {
                    let n = v.pres.slides.len();
                    match v.show {
                        Some(i) if i + 1 < n => v.show = Some(i + 1),
                        _ => v.end_show(window, cx),
                    }
                    cx.notify();
                }))
                .child(slide);
            return div()
                .size_full()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                .child(deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(div().occlude().w(vp.width).h(vp.height).child(show))).with_priority(10))
                .into_any_element();
        }
        // Canvas scale: fit the slide in the pane with a margin.
        let pane_w = f32::from(vp.width) - RAIL_W - 64.;
        let pane_h = f32::from(vp.height) - crate::ribbon::TOTAL_H - 40. - 26. - 64. - NOTES_H;
        self.scale = (pane_w / sw).min(pane_h / sh).max(0.00001);
        let scale = self.scale;
        let n = self.pres.slides.len();
        self.current = self.current.min(n - 1);
        if self.notes_for != Some(self.current) {
            let t = self.pres.slides[self.current].notes.clone();
            self.notes.update(cx, |f, cx| f.set_text(&t, cx));
            self.notes_for = Some(self.current);
        }
        let accent = fluent::accent(Family::Slides);
        let thumbs: Vec<AnyElement> = (0..n)
            .map(|i| {
                let ts = THUMB_W / sw;
                let on = i == self.current;
                div()
                    .id(("slide-thumb", i))
                    .flex()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.end_edit(window, cx);
                        v.current = i;
                        v.selected = None;
                        window.focus(&v.focus);
                        cx.notify();
                    }))
                    .child(div().w(px(18.)).text_size(px(11.)).text_color(if on { accent } else { fluent::text_secondary() }).child((i + 1).to_string()))
                    .child(div().rounded(px(4.)).border_2().border_color(if on { accent } else { gpui::transparent_black() }).child(div().border_1().border_color(fluent::divider()).child(draw::slide(self, i, ts, false))))
                    .into_any_element()
            })
            .collect();
        let rail = div().id("slide-rail").w(px(RAIL_W)).h_full().flex_none().overflow_y_scroll().bg(fluent::window_bg()).border_r_1().border_color(fluent::divider()).py(px(6.)).children(thumbs);
        // The canvas with selection chrome.
        let mut canvas = div().relative().shadow_lg().child(draw::slide(self, self.current, scale, true));
        if let Some(sel) = self.selected.and_then(|i| self.pres.slides[self.current].shapes.get(i)) {
            let (x, y, w, h) = (sel.x as f32 * scale, sel.y as f32 * scale, sel.w as f32 * scale, sel.h as f32 * scale);
            canvas = canvas.child(div().absolute().left(px(x - 1.)).top(px(y - 1.)).w(px(w + 2.)).h(px(h + 2.)).border_1().border_color(accent));
            canvas = canvas.child(div().absolute().left(px(x + w - HANDLE / 2.)).top(px(y + h - HANDLE / 2.)).size(px(HANDLE)).bg(gpui::white()).border_1().border_color(accent).cursor(CursorStyle::ResizeUpLeftDownRight));
            if self.editing {
                let t = sel.text.as_ref();
                let size = t.and_then(|t| t.paras.first().map(|p| p.runs.first().and_then(|r| r.size).unwrap_or(p.def_size))).unwrap_or(18.) * pureoffice_slides::EMU_PER_PT as f32 * scale;
                self.field.update(cx, |f, _| {
                    f.size = size.max(8.);
                    f.line_height = size.max(8.) * 1.25;
                });
                canvas = canvas.child(div().absolute().left(px(x)).top(px(y)).w(px(w.max(80.))).min_h(px(h)).p(px(6.)).bg(gpui::white().opacity(0.96)).border_2().border_color(accent).child(self.field.clone()));
            }
        }
        let origin = std::rc::Rc::new(std::cell::Cell::new(point(px(0.), px(0.))));
        let (o1, o2, o3) = (origin.clone(), origin.clone(), origin);
        let canvas = canvas
            .child(canvas_probe(o1))
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                let o = o2.get();
                let (mx, my) = (f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y));
                let s = v.scale;
                // The resize handle of the current selection first.
                if let Some((sx, sy, sw, sh)) = v.selected.and_then(|i| v.pres.slides[v.current].shapes.get(i)).map(|t| (t.x, t.y, t.w, t.h)) {
                    let (hx, hy) = ((sx + sw) as f32 * s, (sy + sh) as f32 * s);
                    if (mx - hx).abs() <= HANDLE && (my - hy).abs() <= HANDLE {
                        v.checkpoint();
                        v.drag = Some(Drag::Resize { start: ev.position, orig: (sw, sh) });
                        return;
                    }
                }
                let (ex, ey) = ((mx / s) as i64, (my / s) as i64);
                let tol = (6. / s) as i64;
                let hit = v.pres.slides[v.current].shapes.iter().rposition(|sh| ex >= sh.x - tol && ex <= sh.x + sh.w + tol && ey >= sh.y - tol && ey <= sh.y + sh.h + tol);
                if v.editing && hit == v.selected {
                    return;
                }
                v.end_edit(window, cx);
                v.selected = hit;
                if let Some(sh) = hit.map(|i| &v.pres.slides[v.current].shapes[i]) {
                    if ev.click_count >= 2 {
                        v.begin_edit(window, cx);
                        return;
                    }
                    let orig = (sh.x, sh.y);
                    v.checkpoint();
                    v.drag = Some(Drag::Move { start: ev.position, orig });
                }
                window.focus(&v.focus);
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |v, ev: &MouseMoveEvent, _, cx| {
                let _ = o3.get();
                let Some(d) = v.drag else { return };
                if ev.pressed_button != Some(MouseButton::Left) {
                    v.drag = None;
                    return;
                }
                let s = v.scale;
                let Some(sh) = v.shape_mut() else { return };
                match d {
                    Drag::Move { start, orig } => {
                        sh.x = orig.0 + (f32::from(ev.position.x - start.x) / s) as i64;
                        sh.y = orig.1 + (f32::from(ev.position.y - start.y) / s) as i64;
                    }
                    Drag::Resize { start, orig } => {
                        sh.w = (orig.0 + (f32::from(ev.position.x - start.x) / s) as i64).max(12700 * 4);
                        sh.h = (orig.1 + (f32::from(ev.position.y - start.y) / s) as i64).max(12700 * 4);
                    }
                }
                sh.dirty = true;
                v.changed(cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, cx| {
                if v.drag.take().is_some() {
                    // A click without movement leaves an empty undo step; drop it.
                    if v.undo.last().is_some_and(|u| u.len() == v.pres.slides.len() && slides_equal(u, &v.pres.slides)) {
                        v.undo.pop();
                    }
                    cx.notify();
                }
            }));
        div()
            .size_full()
            .flex()
            .track_focus(&self.focus)
            .key_context("Slides")
            .on_key_down(cx.listener(Self::on_key))
            .child(rail)
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().bg(hex(0xE6E6E6)).flex().items_center().justify_center().child(canvas))
                    .child(
                        div()
                            .id("slide-notes")
                            .h(px(NOTES_H))
                            .flex_none()
                            .px(px(16.))
                            .py(px(8.))
                            .bg(fluent::surface())
                            .border_t_1()
                            .border_color(fluent::divider())
                            .overflow_y_scroll()
                            .cursor_text()
                            .on_click(cx.listener(|v, _, window, cx| window.focus(&v.notes.focus_handle(cx))))
                            .child(self.notes.clone()),
                    ),
            )
            .into_any_element()
    }
}

fn slides_equal(a: &[Slide], b: &[Slide]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.shapes.len() == y.shapes.len() && x.shapes.iter().zip(&y.shapes).all(|(p, q)| (p.x, p.y, p.w, p.h) == (q.x, q.y, q.w, q.h) && p.text == q.text && p.fill == q.fill && p.line == q.line && p.rot == q.rot))
}

/// Records the canvas origin each paint (mouse positions are window-based).
fn canvas_probe(o: std::rc::Rc<std::cell::Cell<Point<Pixels>>>) -> impl IntoElement {
    canvas(move |b, _, _| o.set(b.origin), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

pub(crate) fn rgb_of(c: u32) -> Hsla {
    rgb(c & 0xFFFFFF).into()
}
