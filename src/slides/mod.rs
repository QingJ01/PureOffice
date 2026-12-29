//! 演示: the presentation editor. A thumbnail rail, the slide canvas with
//! select / move / resize / edit-text, and 放映 (full-screen slideshow).
//! Shapes are drawn from `pureoffice_slides`' model; saving goes back into
//! the original package.

mod draw;
mod diagrams;
mod freeform;
mod appearance;
mod shadow;
mod presenter;
mod animation;
mod design;
mod format;
mod footer;
mod ink;
pub(crate) mod text;
mod ribbon;
mod table_history;
mod history;
mod smartart_editor;
mod chart_editor;
mod textedit;
mod extras;
mod find;
mod scheme;
mod painter;
mod comments_ui;
mod motion;
mod clips;
mod wordart;
mod textdlg;
mod selpane;
mod guides_ui;
mod actions;
mod handout;
mod spell;
mod thumb_menu;

use crate::fluent;
use crate::input::{TextField, TextFieldEvent};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use gpui::*;
use gpui::prelude::FluentBuilder;
use pureoffice_opc::{Family, FileKind};
use pureoffice_slides::{Kind, Para, Presentation, Run, Shape, Shared, Slide, TextBody, TransitionKind};
use pureoffice_slides::freeform::{Geometry, Handle, Segment};
use std::collections::HashMap;
use std::time::{Duration, Instant};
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
    Rotate { center: Point<Pixels>, start_angle: f32, orig: f32 },
}

impl Drag {
    fn rotation(shape:&Shape,scale:f32,origin:Point<Pixels>,start:Point<Pixels>) -> Self {
        let center=origin+point(px((shape.x+shape.w/2) as f32*scale),px((shape.y+shape.h/2) as f32*scale));
        let start_angle=f32::from(start.y-center.y).atan2(f32::from(start.x-center.x));
        Self::Rotate {center,start_angle,orig:shape.rot}
    }

    fn degrees(self,position:Point<Pixels>,snap:bool) -> Option<f32> {
        let Self::Rotate {center,start_angle,orig}=self else {return None};
        let angle=f32::from(position.y-center.y).atan2(f32::from(position.x-center.x));
        let mut degrees=orig+(angle-start_angle).to_degrees();
        if snap {degrees=(degrees/15.).round()*15.;}
        Some(degrees.rem_euclid(360.))
    }
}

pub struct SlidesView {
    pub pres: Presentation,
    /// The thumbnail rail's scroll position.
    rail_scroll: ScrollHandle,
    pub current: usize,
    pub selected: Option<usize>,
    /// Extra selected shapes (shift-click / 框选); `selected` stays the primary.
    pub extra_sel: std::collections::BTreeSet<usize>,
    /// Rubber band on the canvas (window px) and the canvas origin it started at.
    marquee: Option<(Point<Pixels>, Point<Pixels>)>,
    marquee_origin: (f32, f32),
    path: Option<PathBuf>,
    title: String,
    pub dirty: bool,
    saver: crate::saving::Saver,
    focus: FocusHandle,
    field: Entity<TextField>,
    editing: bool,
    /// 文本框内编辑 of a shape's text (rich, in place); `editing` is set too.
    rich: Option<textedit::Session>,
    /// 查找替换 and the other later tools' state.
    ext: extras::Extras,
    /// When editing a table cell: (shape index, row, col).
    edit_cell: Option<(usize, usize, usize)>,
    /// The table cell last clicked (row/col inserts and deletes use it).
    pub tcell: (usize, usize),
    /// 组合嵌套编辑: indices of the groups we entered (empty = the slide).
    pub group_stack: Vec<usize>,
    /// 单元格选区: (shape id, r0, c0, r1, c1).
    pub cell_sel: Option<(u32, usize, usize, usize, usize)>,
    col_drag: Option<table_history::Drag>,
    /// Dragging a 单元格选区 rectangle.
    cell_drag: bool,
    drag: Option<Drag>,
    curve_mode: bool,
    curve_handle: Option<Handle>,
    curve_drag: Option<freeform::Drag>,
    /// px per EMU on the canvas, from the last frame.
    scale: f32,
    images: HashMap<String, Option<Arc<RenderImage>>>,
    undo: Vec<Presentation>,
    redo: Vec<Presentation>,
    pub show: Option<usize>,
    /// 切换 animation while 放映: kind, start, duration seconds.
    show_anim: Option<(TransitionKind, Instant, f32)>,
    /// 演讲者视图 (`p` while 放映): current slide + notes + next + clock.
    presenter: bool,
    show_started: Option<Instant>,
    audience: Option<AnyWindowHandle>,
    /// The window that drives 放映 navigation (自动换片 steps through it).
    show_window: Option<AnyWindowHandle>,
    /// Bumped on every slide change in 放映; stale 自动换片 timers stop.
    advance_token: u64,
    show_fullscreen: bool,
    presenter_clock: u64,
    animation: animation::Ui,
    pub ribbon: crate::ribbon::RibbonState,
    note: Option<SharedString>,
    /// The colors the 填充 / 轮廓 / 字体颜色 faces apply.
    pub last_fill: u32,
    pub last_line: u32,
    pub last_font_color: u32,
    /// Open password for the next save (标题栏 › 加密); pptx family only.
    pub protection: crate::crypt::ProtectionState,
    /// 备注栏 under the canvas, and the slide its text belongs to.
    notes: Entity<TextField>,
    notes_for: Option<usize>,
    _subs: Vec<Subscription>,
    gradient_dialog: Option<appearance::Dialog>,
    shadow_dialog: Option<shadow::Dialog>,
    /// 超链接 dialog.
    link_dialog: Option<format::Dialog>,
    /// 页眉和页脚 dialog.
    footer_dialog: Option<footer::Dialog>,
    /// 幻灯片浏览 view instead of rail + canvas.
    sorter: bool,
    /// 放映 激光笔 / 画笔 state.
    ink: ink::Ink,
    /// 排练计时: seconds per slide so far, and the slide being timed.
    rehearsal: Option<(Vec<f32>, Option<(usize, Instant)>)>,
    smartart_editor: Option<smartart_editor::Dialog>,
    chart_editor: Option<chart_editor::Dialog>,
    /// 母版视图: editing a slide master or one of its layouts instead of a slide.
    master_mode: bool,
    master_part: Option<String>,
}

impl SlidesView {
    fn build(pres: Presentation, path: Option<PathBuf>, title: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", cx);
            f.multiline = true;
            f.wrap = true;
            f.spell = Some(|_| true);
            f
        });
        let subs = vec![cx.subscribe_in(&field, window, |v: &mut Self, _, ev: &TextFieldEvent, window, cx| {
            if matches!(ev, TextFieldEvent::Cancel) {
                v.end_edit(window, cx);
            }
        })];
        let notes = cx.new(|cx| {
            let mut f = TextField::new(("单击此处添加备注", "Click to add notes"), cx);
            f.multiline = true;
            f.wrap = true;
            f.size = 13.;
            f.spell = Some(|_| true);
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
        SlidesView { protection:crate::crypt::ProtectionState::default(),animation:Default::default(),pres, rail_scroll: ScrollHandle::new(), master_mode:false, master_part:None, current: 0, selected: None, extra_sel: Default::default(), marquee: None, marquee_origin: (0., 0.), path, title, dirty: false, saver: Default::default(), focus: cx.focus_handle(), field, editing: false, rich: None, ext: Default::default(), edit_cell: None, tcell: (0, 0), group_stack: vec![], cell_sel: None, cell_drag: false, col_drag: None, drag: None, curve_mode: false, curve_handle: None, curve_drag: None, scale: 0.0001, images: HashMap::new(), show_anim:None,presenter:false,show_started:None,audience:None, show_window: None, advance_token: 0, link_dialog: None, footer_dialog: None, sorter: false, ink: Default::default(), rehearsal: None,show_fullscreen:false,presenter_clock:0,undo: vec![], redo: vec![], show: None, ribbon: Default::default(), note: None, last_fill: 0x4472C4, last_line: 0x000000, last_font_color: 0xC00000, notes, notes_for: None, _subs: subs,gradient_dialog:None,shadow_dialog:None,smartart_editor:None,chart_editor:None }
    }

    /// Record the slides before a change (撤销).
    pub fn checkpoint(&mut self) {
        self.finish_col_drag();
        self.finish_curve_drag();
        history::record(&mut self.undo,&mut self.redo,&self.pres);
    }

    pub fn changed(&mut self, cx: &mut Context<Self>) {
        let mut changed = true;
        if let Some(part) = self.active_master_part().map(str::to_string) {
            if self.pres.master_part_editable(&part) {
                if let Err(e) = self.pres.master_changed(&part) {
                    self.note = Some(crate::localized_format!("母版包含暂不支持完整编辑的对象：{}", "This master contains objects that cannot be fully edited: {}", e).into());
                }
            } else {
                changed = false;
            }
        } else if let Some(s) = self.pres.slides.get_mut(self.current) {
            let s = &mut **s;
            s.animations.reconcile(&s.shapes);
            s.dirty = true;
        }
        if changed {
            self.dirty = true;
            cx.emit(DocViewEvent::Changed);
        }
        cx.notify();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.finish_col_drag();
        self.finish_curve_drag();
        self.clear_curve_mode();
        if self.rich.is_some() { return self.rich_history(false, cx); }
        if self.editing { return; }
        if history::undo(&mut self.undo,&mut self.redo,&mut self.pres) {
            self.after_history(cx);
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.finish_col_drag();
        self.finish_curve_drag();
        self.clear_curve_mode();
        if self.rich.is_some() { return self.rich_history(true, cx); }
        if self.editing { return; }
        if history::redo(&mut self.undo,&mut self.redo,&mut self.pres) {
            self.after_history(cx);
        }
    }

    fn after_history(&mut self, cx: &mut Context<Self>) {
        self.images.clear();
        self.group_stack.clear();
        self.clear_curve_mode();
        for s in &mut self.pres.slides {
            s.dirty = true;
            s.notes_dirty = true;
        }
        self.notes_for = None;
        if self.master_mode && self.master_part.as_deref().is_some_and(|part| self.pres.pkg.text(part).is_none()) {
            self.master_mode = false;
            self.master_part = None;
        }
        self.current = self.current.min(self.pres.slides.len() - 1);
        self.sync_animation_selection_after_history(cx);
        self.clear_sel();
        self.dirty = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    /// Every selected shape index, primary first.
    pub fn sel_ixs(&self) -> Vec<usize> {
        let n = self.active_shapes().len();
        let mut v: Vec<usize> = self.extra_sel.iter().copied().filter(|i| *i < n).collect();
        if let Some(p) = self.selected.filter(|p| *p < n) {
            v.retain(|i| *i != p);
            v.insert(0, p);
        }
        v
    }

    fn set_sel(&mut self, ixs: Vec<usize>) {
        self.clear_curve_mode();
        self.extra_sel = ixs.iter().skip(1).copied().collect();
        self.selected = ixs.first().copied();
    }

    pub fn clear_sel(&mut self) {
        self.clear_curve_mode();
        self.selected = None;
        self.extra_sel.clear();
    }

    /// Another slide comes up: nothing picked on the old one carries over.
    pub(super) fn go_to_slide(&mut self, i: usize) {
        if self.current == i { return; }
        self.current = i;
        self.clear_sel();
        self.group_stack.clear();
        self.cell_sel = None;
        self.clear_animation_selection();
    }

    /// ⇧-click: add/remove a shape from the selection.
    pub fn toggle_sel(&mut self, i: usize) {
        self.clear_curve_mode();
        if self.extra_sel.remove(&i) {
            if self.selected == Some(i) {
                self.selected = self.extra_sel.iter().next().copied();
            }
        } else if self.selected == Some(i) {
            self.selected = self.extra_sel.iter().next().copied();
            self.extra_sel.remove(&i);
        } else if self.selected.is_none() {
            self.selected = Some(i);
        } else {
            self.extra_sel.insert(i);
        }
    }

    /// 组合 (⌘G): wrap the selected shapes in a `grpSp`.
    pub fn group_selected(&mut self, cx: &mut Context<Self>) {
        if self.editing { return; }
        let ixs = self.sel_ixs();
        if ixs.len() < 2 {
            return;
        }
        let shapes = self.active_shapes();
        let min_x = ixs.iter().map(|&i| shapes[i].x).min().unwrap_or(0);
        let min_y = ixs.iter().map(|&i| shapes[i].y).min().unwrap_or(0);
        let max_x = ixs.iter().map(|&i| shapes[i].x + shapes[i].w).max().unwrap_or(0);
        let max_y = ixs.iter().map(|&i| shapes[i].y + shapes[i].h).max().unwrap_or(0);
        let id = self.next_shape_id();
        let mut g = Shape::new(id, &format!("组合 {id}"), "rect", (min_x, min_y, max_x - min_x, max_y - min_y));
        g.kind = Kind::Group;
        let at = *ixs.iter().min().unwrap();
        let done = self.restack(|v| {
            g.children = ixs.iter().map(|&i| v[i].clone()).collect();
            let mut sorted = ixs.clone();
            sorted.sort_unstable_by(|a, b| b.cmp(a));
            for i in sorted {
                v.remove(i);
            }
            v.insert(at, g);
        }, cx);
        if !done { return; }
        self.set_sel(vec![at]);
        self.changed(cx);
    }

    /// 取消组合 (⇧⌘G): replaces every selected group with its children.
    pub fn ungroup_selected(&mut self, cx: &mut Context<Self>) {
        if self.editing { return; }
        if !self.pres.slides[self.current].animations.editable() {self.note=Some("只读时间树：不能取消组合 / Read-only timing: cannot ungroup targets".into());cx.notify();return;}
        let ixs = self.sel_ixs();
        let groups: Vec<usize> = ixs
            .iter()
            .copied()
            .filter(|&i| self.active_shape(i).is_some_and(|s| s.kind == Kind::Group && s.diagram_parts.is_none() && !s.children.is_empty()))
            .collect();
        if groups.is_empty() {
            return;
        }
        let mut added: Vec<usize> = vec![];
        let done = self.restack(|v| {
            let mut offset = 0;
            for i in groups {
                let at = i + offset;
                let kids = v.remove(at).children;
                offset += kids.len() - 1;
                for (k, mut c) in kids.into_iter().enumerate() {
                    c.dirty = true;
                    v.insert(at + k, c);
                    added.push(at + k);
                }
            }
        }, cx);
        if done {
            self.set_sel(added);
            self.changed(cx);
        }
    }

    fn active_master_part(&self) -> Option<&str> {
        self.master_mode.then_some(self.master_part.as_deref()).flatten()
    }

    pub fn in_master_mode(&self) -> bool {
        self.master_mode
    }

    pub(super) fn master_mode_blocked(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.master_mode { return false; }
        self.note = Some(crate::settings::tr("请先关闭母版视图，再编辑幻灯片或使用放映/插图功能", "Close master view before editing slides or using slideshow/illustration features").into());
        cx.notify();
        true
    }

    pub fn master_pages(&self) -> Vec<(String, String, bool)> {
        self.pres.master_pages()
    }

    fn select_master_part(&mut self, part: &str, cx: &mut Context<Self>) {
        if self.editing { return; }
        let editable = self.pres.ensure_master_part(part);
        self.master_mode = true;
        self.master_part = Some(part.to_string());
        self.clear_sel();
        self.group_stack.clear();
        self.clear_curve_mode();
        self.animation.pane = false;
        if !editable {
            self.note = Some(crate::settings::tr("此母版或版式包含暂不支持完整编辑的对象，已按只读打开", "This master or layout contains objects that cannot be fully edited; opened read-only").into());
        }
        cx.notify();
    }

    pub fn toggle_master_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.master_mode {
            self.close_master_view(window, cx);
            return;
        }
        self.end_edit(window, cx);
        if self.editing { return; }
        let Some(part) = self.pres.master_part_for_slide(self.current) else {
            self.note = Some(crate::settings::tr("此演示文稿没有幻灯片母版", "This presentation has no slide master").into());
            cx.notify();
            return;
        };
        self.select_master_part(&part, cx);
        window.focus(&self.focus);
    }

    pub fn close_master_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);
        if self.editing { return; }
        self.master_mode = false;
        self.master_part = None;
        self.clear_sel();
        self.group_stack.clear();
        self.clear_curve_mode();
        window.focus(&self.focus);
        cx.notify();
    }

    pub fn set_master_background(&mut self, color: Option<u32>, cx: &mut Context<Self>) {
        let Some(part) = self.active_master_part().map(str::to_string) else { return };
        if !self.pres.master_part_editable(&part) { return; }
        self.checkpoint();
        self.pres.set_master_background(&part, color);
        self.changed(cx);
    }

    fn next_shape_id(&self) -> u32 {
        if let Some(part) = self.active_master_part() {
            self.pres.master_next_shape_id(part)
        } else {
            self.pres.next_shape_id(self.current)
        }
    }

    /// Shapes of the current editing context: the slide/master, or a group's children.
    fn active_shapes(&self) -> &[Shape] {
        let mut list: &[Shape] = if let Some(part) = self.active_master_part() {
            match self.pres.master_shapes(part) {
                Some(shapes) => shapes,
                None => return &[],
            }
        } else {
            match self.pres.slides.get(self.current) {
                Some(s) => &s.shapes,
                None => return &[],
            }
        };
        for g in &self.group_stack {
            let Some(s) = list.get(*g) else { return &[] };
            list = &s.children;
        }
        list
    }

    /// The shapes of the slide or master itself, whichever group is open.
    fn root_vec_mut(&mut self) -> Option<&mut Vec<Shape>> {
        if let Some(part) = self.active_master_part().map(str::to_string) {
            if !self.pres.master_part_editable(&part) { return None; }
            self.pres.master_shapes_mut(&part)
        } else {
            Some(&mut self.pres.slides.get_mut(self.current)?.shapes)
        }
    }

    fn active_vec_mut(&mut self) -> Option<&mut Vec<Shape>> {
        let stack = self.group_stack.clone();
        let mut v = self.root_vec_mut()?;
        for g in stack {
            v = &mut v.get_mut(g)?.children;
        }
        Some(v)
    }

    /// Takes objects out of the slide (or the opened group), or changes their
    /// order, as an undo step. A group from a file that can't be written back
    /// that way says so instead, and nothing changes.
    fn restack(&mut self, f: impl FnOnce(&mut Vec<Shape>), cx: &mut Context<Self>) -> bool {
        if self.finish_col_drag() { self.changed(cx); }
        self.finish_curve_drag();
        let stack = self.group_stack.clone();
        let Some(mut list) = self.root_vec_mut().map(|v| v.clone()) else { return false };
        let done = match stack.split_first() {
            None => { f(&mut list); Ok(()) }
            Some((&top, path)) => {
                let Some(shape) = list.get_mut(top) else { return false };
                let mut group = Some(&mut *shape);
                for &i in path { group = group.and_then(|g| g.children.get_mut(i)); }
                let Some(group) = group else { return false };
                group.edit_children(|v| { f(v); Ok(()) }).and_then(|_| shape.settle_groups())
            }
        };
        if let Err(e) = done {
            self.note = Some(crate::localized_format!("无法完整保留此组合的原有内容，没有改动：{}", "This group can't be kept intact, so nothing was changed: {}", e).into());
            cx.notify();
            return false;
        }
        self.checkpoint();
        if let Some(v) = self.root_vec_mut() { *v = list; }
        true
    }

    fn active_shape(&self, i: usize) -> Option<&Shape> {
        self.active_shapes().get(i)
    }

    fn active_shape_mut(&mut self, i: usize) -> Option<&mut Shape> {
        let v = self.active_vec_mut()?;
        v.get_mut(i)
    }

    /// The 旋转手柄's centre (above the selection's top edge, turned with it).
    fn rotate_handle(s: &Shape, scale: f32) -> (f32, f32) {
        let (cx, cy) = ((s.x + s.w / 2) as f32 * scale, (s.y + s.h / 2) as f32 * scale);
        let (hx, hy) = ((s.x + s.w / 2) as f32 * scale, s.y as f32 * scale - HANDLE * 2.5);
        let (dx, dy) = (hx - cx, hy - cy);
        let r = s.rot.to_radians();
        (cx + dx * r.cos() - dy * r.sin(), cy + dx * r.sin() + dy * r.cos())
    }

    fn shape_mut(&mut self) -> Option<&mut Shape> {
        let i = self.selected?;
        self.active_shape_mut(i)
    }

    fn clear_curve_mode(&mut self) {
        self.finish_curve_drag();
        self.curve_mode = false;
        self.curve_handle = None;
    }

    fn finish_curve_drag(&mut self) {
        let Some(drag) = self.curve_drag.take() else { return };
        let master_same = self.active_master_part().is_none_or(|part| self.pres.pkg.text(part) == drag.before.pkg.text(part));
        if !master_same || !slides_equal(&drag.before.slides, &self.pres.slides) {
            self.undo.push(drag.before);
            if self.undo.len() > 100 { self.undo.remove(0); }
            self.redo.clear();
        } else {
            self.pres = drag.before;
            self.dirty = drag.was_dirty;
        }
    }

    fn cancel_curve_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.curve_drag.take() else { return };
        self.pres = drag.before;
        self.dirty = drag.was_dirty;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    pub fn toggle_curve_mode(&mut self, cx: &mut Context<Self>) {
        self.finish_curve_drag();
        if self.editing { return; }
        if self.curve_mode { self.clear_curve_mode(); cx.notify(); return; }
        let Some(s) = self.selected.and_then(|i| self.active_shape(i)) else { return };
        let Some(g) = &s.freeform else {
            self.note = Some(crate::settings::tr("此自定义形状的曲线格式暂不支持编辑", "This custom curve format is not supported for editing").into());
            cx.notify();
            return;
        };
        if !g.editable() {
            self.note = Some(crate::settings::tr("此曲线包含过多控制点，暂不支持编辑", "This curve has too many control points to edit").into());
            cx.notify();
            return;
        }
        self.note = None;
        self.curve_mode = true;
        self.curve_handle = None;
        cx.notify();
    }

    pub fn insert_freeform(&mut self, cx: &mut Context<Self>) {
        self.finish_curve_drag();
        if self.editing { return; }
        self.checkpoint();
        let (w, h) = self.pres.size;
        let (sw, sh) = (w / 3, h / 3);
        let id = self.next_shape_id();
        let mut s = Shape::new(id, &format!("Curve {id}"), "custom", ((w - sw) / 2, (h - sh) / 2, sw, sh));
        s.freeform = Some(Geometry::sample());
        s.fill = None;
        s.line = Some((self.last_line, 2.25));
        if let Some(v) = self.active_vec_mut() { v.push(s); self.selected = Some(v.len() - 1); }
        self.note = None;
        self.curve_mode = true;
        self.curve_handle = None;
        self.changed(cx);
    }

    pub fn add_curve_node(&mut self, cx: &mut Context<Self>) {
        let Some(mut g) = self.selected.and_then(|i| self.active_shape(i)).and_then(|s| s.freeform.clone()) else {
            self.note = Some(crate::settings::tr("当前对象没有可编辑的曲线", "The selected object has no editable curve").into());
            cx.notify();
            return;
        };
        let path = self.curve_handle.map(|h| h.path).unwrap_or(0);
        let segments = match g.paths.get(path) { Some(p) => &p.segments, None => return };
        let start = self.curve_handle.map(|h| h.segment + usize::from(matches!(segments.get(h.segment), Some(Segment::Move(_))))).unwrap_or(0);
        let Some(segment) = (start..segments.len()).find(|&i| matches!(&segments[i], Segment::Line(_) | Segment::Quad(_, _) | Segment::Cubic(_, _, _))) else { return };
        if !g.split_segment(path, segment) { return; }
        let handle = g.handles().into_iter().find(|h| h.path == path && h.segment == segment && !h.control);
        self.checkpoint();
        if let Some(s) = self.shape_mut() { s.freeform = Some(g); s.restyled = true; s.dirty = true; }
        self.note = None;
        self.curve_mode = true;
        self.curve_handle = handle;
        self.changed(cx);
    }

    pub fn delete_curve_node(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.curve_handle else {
            self.note = Some(crate::settings::tr("请选择要删除的锚点", "Select an anchor point to delete").into());
            cx.notify();
            return;
        };
        if h.control {
            self.note = Some(crate::settings::tr("控制柄不能删除；请选择锚点", "Control handles cannot be deleted; select an anchor point").into());
            cx.notify();
            return;
        }
        let Some(mut g) = self.selected.and_then(|i| self.active_shape(i)).and_then(|s| s.freeform.clone()) else {
            self.note = Some(crate::settings::tr("当前对象没有可编辑的曲线", "The selected object has no editable curve").into());
            cx.notify();
            return;
        };
        if !g.remove_anchor(h) {
            self.note = Some(crate::settings::tr("至少保留两个锚点；此路径目前不能删除该锚点", "Keep at least two anchors; this path cannot delete that anchor").into());
            cx.notify();
            return;
        }
        self.note = None;
        self.checkpoint();
        if let Some(s) = self.shape_mut() { s.freeform = Some(g); s.restyled = true; s.dirty = true; }
        self.curve_handle = None;
        self.changed(cx);
    }

    pub fn toggle_curve_closed(&mut self, cx: &mut Context<Self>) {
        let path = self.curve_handle.map(|h| h.path).unwrap_or(0);
        let Some(mut g) = self.selected.and_then(|i| self.active_shape(i)).and_then(|s| s.freeform.clone()) else { return };
        if !g.toggle_closed(path) { return; }
        self.checkpoint();
        if let Some(s) = self.shape_mut() { s.freeform = Some(g); s.restyled = true; s.dirty = true; }
        self.note = None;
        self.changed(cx);
    }

    /// 节 headers go above the first slide of each section, and 默认节 above
    /// the slides before the first one.
    fn has_sections(&self) -> bool { self.pres.slides.iter().any(|s| s.section.is_some()) }

    /// The room each thumbnail takes in the rail, with the 节 header above it.
    fn thumb_heights(&self, window: &Window) -> Vec<f32> {
        let line = crate::ui::line_h(11., window);
        let thumb = (THUMB_W * self.pres.size.1 as f32 / self.pres.size.0 as f32 + 6.).max(line) + 12.;
        let sections = self.has_sections();
        self.pres.slides.iter().enumerate().map(|(i, s)| if sections && (i == 0 || s.section.is_some()) { thumb + line + 10. } else { thumb }).collect()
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
        if self.editing || self.master_mode_blocked(cx) { return; }
        self.checkpoint();
        self.clear_curve_mode();
        self.group_stack.clear();
        self.cell_sel = None;
        self.current = self.pres.add_slide(Some(self.current), None);
        self.clear_animation_selection();
        self.clear_sel();
        self.changed(cx);
    }

    pub fn duplicate_slide(&mut self, cx: &mut Context<Self>) {
        if self.editing || self.master_mode_blocked(cx) { return; }
        self.checkpoint();
        self.clear_curve_mode();
        self.group_stack.clear();
        self.cell_sel = None;
        self.current = self.pres.duplicate_slide(self.current);
        self.clear_animation_selection();
        self.clear_sel();
        self.changed(cx);
    }

    pub fn delete_slide(&mut self, cx: &mut Context<Self>) {
        if self.editing || self.master_mode_blocked(cx) { return; }
        if self.pres.slides.len() > 1 {
            self.checkpoint();
            self.clear_curve_mode();
            self.group_stack.clear();
            self.cell_sel = None;
            self.pres.delete_slide(self.current);
            self.current = self.current.min(self.pres.slides.len() - 1);
            self.clear_animation_selection();
            self.clear_sel();
            self.changed(cx);
        }
    }

    pub fn move_slide(&mut self, up: bool, cx: &mut Context<Self>) {
        if self.editing || self.master_mode_blocked(cx) { return; }
        let to = if up { self.current.checked_sub(1) } else { Some(self.current + 1).filter(|t| *t < self.pres.slides.len()) };
        if let Some(to) = to {
            self.checkpoint();
            self.clear_curve_mode();
            self.pres.move_slide(self.current, to);
            self.current = to;
            self.clear_animation_selection();
            self.changed(cx);
        }
    }

    // ---- shape commands

    pub fn insert_shape(&mut self, geom: &str, text: bool, cx: &mut Context<Self>) {
        if self.editing { return; }
        self.checkpoint();
        self.clear_curve_mode();
        let (w, h) = self.pres.size;
        let id = self.next_shape_id();
        let name = if text { format!("TextBox {id}") } else { format!("Shape {id}") };
        let line = matches!(geom, "line" | "arrow");
        let (sw, sh) = if text { (w / 3, h / 10) } else if line { (w / 4, h / 6) } else { (w / 5, h / 4) };
        let mut s = Shape::new(id, &name, if line { "line" } else { geom }, ((w - sw) / 2, (h - sh) / 2, sw, sh));
        if line {
            s.line = Some((*self.pres.theme.colors.get("accent1").unwrap_or(&0x2B6CD8), 2.25));
            s.arrow = geom == "arrow";
        } else if text {
            s.text = Some(TextBody { paras: vec![Para { runs: vec![Run { text: crate::settings::tr("单击编辑文本", "Click to edit text").into(), size: Some(18.), ..Default::default() }], def_size: 18., ..Default::default() }], scale: 1., font: pureoffice_slides::Hint(self.pres.theme.minor_font.clone()), ..Default::default() });
        } else {
            s.fill = Some(*self.pres.theme.colors.get("accent1").unwrap_or(&0x2B6CD8));
            s.line = None;
            s.text = Some(TextBody { paras: vec![Para { def_size: 18., align: pureoffice_slides::Align::Center, ..Default::default() }], anchor: pureoffice_slides::Anchor::Middle, scale: 1., color: 0xFFFFFF, own_color: pureoffice_slides::Hint(true), font: pureoffice_slides::Hint(self.pres.theme.minor_font.clone()), ..Default::default() });
        }
        if let Some(v) = self.active_vec_mut() {
            v.push(s);
            self.selected = Some(v.len() - 1);
        }
        self.changed(cx);
    }

    /// 插入 › 表格: a `rows`×`cols` table centred on the slide, with 表格工具 open.
    pub fn insert_table(&mut self, rows: usize, cols: usize, cx: &mut Context<Self>) {
        if self.editing { return; }
        self.checkpoint();
        self.clear_curve_mode();
        let (w, h) = self.pres.size;
        let (tw, th) = (w * 7 / 10, h / 18 * rows as i64);
        let accent = *self.pres.theme.colors.get("accent1").unwrap_or(&0x2B6CD8);
        let s = Shape::new_table(self.next_shape_id(), ((w - tw) / 2, (h - th) / 2, tw, th), rows, cols, accent);
        if let Some(v) = self.active_vec_mut() {
            v.push(s);
            self.selected = Some(v.len() - 1);
        }
        (self.tcell, self.cell_sel) = ((0, 0), None);
        if let Some(i) = ribbon::ribbon().tabs.iter().position(|t| t.id == "sl-table") { self.ribbon.tab = i; }
        self.changed(cx);
    }

    /// Add a blank master and open it.
    pub fn insert_master(&mut self, cx: &mut Context<Self>) {
        if !self.master_mode { return; }
        self.checkpoint();
        let n = self.master_pages().iter().filter(|(_, _, is_master)| *is_master).count() + 1;
        match self.pres.add_master(&crate::localized_format!("自定义母版 {}", "Custom Master {}", n)) {
            Ok((master, _)) => {
                self.select_master_part(&master, cx);
                self.dirty = true;
                cx.emit(DocViewEvent::Changed);
            }
            Err(e) => self.note = Some(crate::localized_format!("无法插入母版：{}", "Could not insert master: {}", e).into()),
        }
        cx.notify();
    }

    /// Add a blank layout under the current master and open it.
    pub fn insert_master_layout(&mut self, cx: &mut Context<Self>) {
        let Some(part) = self.active_master_part().map(str::to_string) else { return };
        let Some(master) = self.pres.master_of_part(&part) else { return };
        self.checkpoint();
        let n = self.master_pages().iter().filter(|(_, _, is_master)| !is_master).count() + 1;
        match self.pres.add_master_layout(&master, &crate::localized_format!("自定义版式 {}", "Custom Layout {}", n)) {
            Ok(layout) => {
                self.select_master_part(&layout, cx);
                self.dirty = true;
                cx.emit(DocViewEvent::Changed);
            }
            Err(e) => self.note = Some(crate::localized_format!("无法插入版式：{}", "Could not insert layout: {}", e).into()),
        }
        cx.notify();
    }

    /// Delete the current unused master/layout, then open its nearest parent.
    pub fn delete_master_page(&mut self, cx: &mut Context<Self>) {
        let Some(part) = self.active_master_part().map(str::to_string) else { return };
        let Some((_, _, is_master)) = self.master_pages().into_iter().find(|(p, _, _)| p == &part) else { return };
        let parent = self.pres.master_of_part(&part);
        self.checkpoint();
        let result = if is_master { self.pres.delete_master(&part) } else { self.pres.delete_master_layout(&part) };
        match result {
            Ok(()) => {
                let next = if !is_master { parent } else { None }.filter(|p| self.pres.pkg.text(p).is_some())
                    .or_else(|| self.master_pages().into_iter().find(|(_, _, is_master)| *is_master).map(|(p, _, _)| p));
                if let Some(next) = next { self.select_master_part(&next, cx); }
                self.dirty = true;
                cx.emit(DocViewEvent::Changed);
            }
            Err(e) => {
                self.undo.pop();
                self.note = Some(crate::localized_format!("无法删除：{}", "Could not delete: {}", e).into());
            }
        }
        cx.notify();
    }

    /// Insert a placeholder into the current master/layout (母版视图).
    pub fn insert_master_placeholder(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        if self.editing { return; }
        let Some(part) = self.active_master_part().map(str::to_string) else { return };
        if !self.pres.master_part_editable(&part) { return; }
        fn placeholders(shapes: &[Shape], out: &mut Vec<(String, Option<u32>)>) {
            for shape in shapes {
                if let Some(ph) = &shape.ph { out.push(ph.clone()); }
                placeholders(&shape.children, out);
            }
        }
        let mut existing = vec![];
        placeholders(self.active_shapes(), &mut existing);
        if matches!(kind, "title" | "ctrTitle" | "subTitle" | "dt" | "ftr" | "sldNum") && existing.iter().any(|(t, _)| t == kind) {
            self.note = Some(crate::settings::tr("此占位符已存在", "This placeholder already exists").into());
            cx.notify();
            return;
        }
        let idx = if matches!(kind, "body" | "obj") {
            let used: std::collections::BTreeSet<u32> = existing.iter().filter_map(|(_, i)| *i).collect();
            Some((1..=255).find(|i| !used.contains(i)).unwrap_or(1))
        } else {
            None
        };
        self.checkpoint();
        self.clear_curve_mode();
        let (w, h) = self.pres.size;
        let id = self.next_shape_id();
        let frame = match kind {
            "title" | "ctrTitle" => (w / 10, h / 10, w * 4 / 5, h / 8),
            "subTitle" => (w / 5, h * 3 / 10, w * 3 / 5, h / 8),
            "dt" => (w / 20, h * 9 / 10, w / 4, h / 20),
            "ftr" => (w * 3 / 8, h * 9 / 10, w / 4, h / 20),
            "sldNum" => (w * 17 / 20, h * 9 / 10, w / 12, h / 20),
            _ => (w / 10, h * 3 / 10, w * 4 / 5, h / 2),
        };
        let mut shape = Shape::new(id, &format!("Placeholder {id}"), "rect", frame);
        shape.ph = Some((kind.into(), idx));
        shape.text = Some(TextBody { paras: vec![Para { def_size: if matches!(kind, "title" | "ctrTitle") { 32. } else { 18. }, ..Default::default() }], scale: 1., ..Default::default() });
        if let Some(v) = self.active_vec_mut() {
            v.push(shape);
            self.selected = Some(v.len() - 1);
        }
        self.changed(cx);
    }

    pub fn insert_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window,cx); if self.editing { return; }
        if self.master_mode {
            self.note = Some(crate::settings::tr("母版视图暂不支持插入媒体", "Inserting media in master view is not supported yet").into());
            cx.notify();
            return;
        }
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
                v.clear_curve_mode();
                if let Some(list) = v.active_vec_mut() {
                    list.push(s);
                    v.selected = Some(list.len() - 1);
                }
                v.changed(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The current table's width vector in EMU (padded to `cols`).
    fn table_widths(s: &Shape, cols: usize) -> Vec<i64> {
        pureoffice_slides::tables::sizes(s.w,&s.table_cols,cols)
    }

    /// A canvas point inside the selected table: (row, col, is column edge).
    fn table_hit(&self, ex: i64, ey: i64) -> Option<(usize, usize, Option<usize>)> {
        let s = self.active_shape(self.selected?)?;
        if s.kind != Kind::Table || s.w <= 0 || s.h <= 0 {
            return None;
        }
        if ex < s.x || ex > s.x + s.w || ey < s.y || ey > s.y + s.h {
            return None;
        }
        let rows = s.table.len().max(1);
        let cols = s.table.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
        let widths = Self::table_widths(s, cols);
        let (row,col) = s.cell_at(ex,ey)?;
        let mut x = s.x;
        let mut edge = None;
        let tol = (self.scale.recip() * 5.) as i64;
        for (i, w) in widths.iter().enumerate() {
            x += *w;
            if i + 1 < cols && (ex - x).abs() <= tol {
                edge = Some(i);
            }
            if ex < x {
                break;
            }
        }
        Some((row.min(rows - 1), col, edge))
    }

    /// Is the primary selection a 表格?
    pub fn is_table(&self) -> bool {
        self.table_shape().is_some()
    }

    pub fn table_shape(&self) -> Option<&Shape> {
        self.selected.and_then(|i| self.active_shape(i)).filter(|s| s.kind == Kind::Table)
    }

    /// The picked cell range of the selected table (normalised over merges).
    pub fn cell_range(&self) -> Option<[usize; 4]> {
        let s = self.table_shape()?;
        let (r, c) = self.tcell;
        let (_, r0, c0, r1, c1) = self.cell_sel.filter(|sel| sel.0 == s.id).unwrap_or((s.id, r, c, r, c));
        s.table_selection(r0, c0, r1, c1)
    }

    fn finish_col_drag(&mut self)->bool {
        self.col_drag.take().is_some_and(|d|d.finish(&mut self.pres,&mut self.dirty,&mut self.undo,&mut self.redo))
    }

    fn table_mutation(&mut self,index:usize,f:impl FnOnce(&mut Shape),cx:&mut Context<Self>)->bool {
        self.finish_col_drag();let mut path=self.group_stack.clone();path.push(index);
        let changed=table_history::mutate(&mut self.pres,&mut self.undo,&mut self.redo,self.current,&path,f);if changed {self.changed(cx);}changed
    }

    /// 表格: insert a row/column after the current cell (once when already there).
    pub fn table_insert(&mut self, row: bool, window:&mut Window, cx: &mut Context<Self>) {
        if self.master_mode_blocked(cx) { return; }
        self.end_edit(window,cx);if self.editing {return;}
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.kind==Kind::Table) else {return;};let count=if row {s.table.len()} else {s.table.first().map_or(0,Vec::len)};if count==0||count>=256 {return;}
        let (r, c) = self.tcell;
        let mut next = self.tcell;
        self.table_mutation(self.selected.unwrap(),|s| {
            let st=s.cell_style(r,c);let at=if row {(r+st.row_span).min(s.table.len())} else {(c+st.grid_span).min(s.table.first().map_or(0,Vec::len))};
            if s.table_axis(row,true,at) {next=if row {(at,c)} else {(r,at)};}
        },cx);
        self.tcell = self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.cell_anchor(next.0,next.1)).unwrap_or(next);
        self.cell_sel=None;
    }

    /// 表格: delete the current row / column (the last one is kept).
    pub fn table_delete(&mut self, row: bool, window:&mut Window, cx: &mut Context<Self>) {
        if self.master_mode_blocked(cx) { return; }
        self.end_edit(window,cx);if self.editing {return;}
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.kind==Kind::Table) else {return;};if (if row {s.table.len()} else {s.table.first().map_or(0,Vec::len)})<=1 {return;}
        let (r, c) = self.tcell;
        let mut next = self.tcell;
        self.table_mutation(self.selected.unwrap(),|s| {if s.table_axis(row,false,if row {r} else {c}) {next=(r.min(s.table.len()-1),c.min(s.table[0].len()-1));}},cx);
        self.tcell = self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.cell_anchor(next.0,next.1)).unwrap_or(next);
        self.cell_sel=None;
    }

    pub fn table_merge(&mut self,split:bool,window:&mut Window,cx:&mut Context<Self>) {
        if self.master_mode_blocked(cx) { return; }
        self.end_edit(window,cx);if self.editing {return;}let Some(index)=self.selected else {return;};let Some(s)=self.active_shape(index).filter(|s|s.kind==Kind::Table) else {return;};let id=s.id;let (r,c)=self.tcell;let (_,r0,c0,r1,c1)=self.cell_sel.filter(|sel|sel.0==id).unwrap_or((id,r,c,r,c));let Some(range)=s.table_selection(r0,c0,r1,c1) else {return;};
        self.table_mutation(index,|s| {if split {s.table_unmerge(range);}else{s.table_merge(range);}},cx);self.tcell=(range[0],range[1]);self.cell_sel=Some((id,range[0],range[1],range[2],range[3]));cx.notify();
    }

    pub fn delete_shape(&mut self, cx: &mut Context<Self>) {
        if self.editing { return; }
        if !self.master_mode && !self.pres.slides[self.current].animations.editable() {self.note=Some("此页包含只读时间树，不能删除目标 / Read-only timing: shape deletion disabled to protect targets".into());cx.notify();return;}
        let mut ixs = self.sel_ixs();
        if ixs.is_empty() {
            return;
        }
        ixs.sort_unstable_by(|a, b| b.cmp(a));
        let done = self.restack(|v| for i in ixs {
            if i < v.len() {
                v.remove(i);
            }
        }, cx);
        if !done { return; }
        self.clear_sel();
        self.changed(cx);
    }

    /// Apply `f` to every run of the selected shape (B / I / U / size / colour).
    pub fn style_runs(&mut self, f: impl Fn(&mut Run, f32), cx: &mut Context<Self>) {
        if self.rich.is_some() { return self.rich_style(f, cx); }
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
        if let Some(runs) = self.rich_runs() { return !runs.is_empty() && runs.iter().all(get); }
        let Some(t) = self.selected.and_then(|i| self.active_shape(i)).and_then(|s| s.text.as_ref()) else { return false };
        let mut runs = t.paras.iter().flat_map(|p| &p.runs).peekable();
        runs.peek().is_some() && runs.all(get)
    }

    pub fn align(&mut self, a: pureoffice_slides::Align, cx: &mut Context<Self>) {
        if self.rich.is_some() { return self.rich_paras(move |p| p.align = a, cx); }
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
        if self.is_table() {
            if self.master_mode {
                self.note = Some(crate::settings::tr("母版视图暂不支持编辑表格单元格", "Editing table cells in master view is not supported yet").into());
                cx.notify();
                return;
            }
            let (r,col)=self.tcell;self.table_mutation(self.selected.unwrap(),|s| {if s.table.get(r).and_then(|r|r.get(col)).is_some()&&s.cell_style(r,col).fill!=c {s.set_cell_fill(r,col,c);}},cx);return;
        }
        self.restyle(move |s| {s.fill=c;s.fill_grad=None;}, cx);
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
    pub fn arrange(&mut self, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.selected else { return };
        let n = self.active_shapes().len();
        if n == 0 { return; }
        let j = match to {
            "front" => n - 1,
            "forward" => (i + 1).min(n - 1),
            "backward" => i.saturating_sub(1),
            _ => 0,
        };
        self.move_shape_to(i, j, window, cx);
    }

    /// 对齐 against the slide (one object, as PowerPoint does).
    pub fn align_shape(&mut self, how: &str, cx: &mut Context<Self>) {
        let (w, h) = self.pres.size;
        self.restyle_frame(move |s| {let (x,y)=match how {
            "left" => (0,s.y),
            "center" => ((w - s.w) / 2,s.y),
            "right" => (w - s.w,s.y),
            "top" => (s.x,0),
            "middle" => (s.x,(h - s.h) / 2),
            _ => (s.x,h - s.h),
        };s.set_frame((x,y,s.w,s.h));}, cx);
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

    /// The face the selected text draws in where a run names none: its body's
    /// theme font (标题 the major one, else the minor).
    pub(super) fn body_font(&self) -> String {
        let body = self.rich_body().or_else(|| self.selected.and_then(|i| self.active_shape(i)).and_then(|s| s.text.clone()));
        [body.map(|t| t.font.0).unwrap_or_default(), self.pres.theme.minor_font.clone()].into_iter().find(|f| !f.is_empty()).unwrap_or_else(|| "等线".into())
    }

    /// The first run's typeface / size, for the Ribbon boxes.
    pub fn font_value(&self) -> (String, String) {
        if let Some(r) = self.rich_runs().and_then(|r| r.into_iter().next()) {
            let font = r.font.clone().unwrap_or_else(|| self.body_font());
            return (font, format!("{}", r.size.or(self.rich_def_size()).unwrap_or(18.)));
        }
        let s = self.selected.and_then(|i| self.active_shape(i));
        let p = s.and_then(|s| s.text.as_ref()).and_then(|t| t.paras.iter().find(|p| !p.runs.is_empty()).or(t.paras.first()));
        let r = p.and_then(|p| p.runs.first());
        let font = r.and_then(|r| r.font.clone()).unwrap_or_else(|| self.body_font());
        let size = p.map(|p| r.and_then(|r| r.size).unwrap_or(p.def_size)).map(|z| format!("{z}")).unwrap_or_default();
        (font, size)
    }

    pub fn new_slide_layout(&mut self, layout: Option<String>, cx: &mut Context<Self>) {
        if self.editing || self.master_mode_blocked(cx) { return; }
        self.checkpoint();
        self.clear_curve_mode();
        let i = self.pres.add_slide(Some(self.current), layout.as_deref());
        self.go_to_slide(i);
        self.changed(cx);
    }

    fn begin_table_cell(&mut self, shape: usize, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        // What was typed elsewhere is stored first: the cells share one field.
        self.end_edit(window, cx);
        if self.editing { return; }
        let Some(sh) = self.active_shape(shape) else { return };
        let Some((row,col))=sh.cell_anchor(row,col) else {return;};
        let text = sh.table.get(row).and_then(|r| r.get(col)).map(|c| c.plain()).unwrap_or_default();
        self.field.update(cx, |f, cx| {
            f.set_text(&text, cx);
            f.select_all_text(cx);
        });
        self.clear_curve_mode();
        self.selected = Some(shape);
        self.tcell = (row, col);
        self.edit_cell = Some((shape, row, col));
        self.editing = true;
        let handle = self.field.focus_handle(cx);
        window.defer(cx, move |window, _| window.focus(&handle));
        cx.notify();
    }

    fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing { window.focus(&self.field.focus_handle(cx)); return; }
        self.clear_curve_mode();
        if let Some(reason)=self.diagram_read_only_reason() { self.note=Some(reason.into());cx.notify();return; }
        if let Some(text)=self.diagram_text() {
            self.field.update(cx,|f,cx| { f.set_text(&text,cx); f.select_all_text(cx); }); self.editing=true;
            self.note=Some(self.diagram_hint());
            let handle=self.field.focus_handle(cx); window.defer(cx,move |w,_|w.focus(&handle)); cx.notify(); return;
        }
        self.rich_begin(None, window, cx);
    }

    /// 双击 a text box: edit it with the caret at `at` (slide px).
    fn begin_edit_at(&mut self, at: (f32, f32), window: &mut Window, cx: &mut Context<Self>) {
        if self.editing || self.diagram_read_only_reason().is_some() || self.diagram_text().is_some() { return self.begin_edit(window, cx); }
        self.clear_curve_mode();
        self.rich_begin(Some(at), window, cx);
    }

    /// Put the field's lines back as paragraphs, keeping the first run's
    /// and first paragraph's formatting.
    fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finish_col_drag() {self.changed(cx);}
        self.finish_curve_drag();
        if !self.editing {
            return;
        }
        if self.rich_end() { window.focus(&self.focus); cx.notify(); return; }
        self.editing = false;
        let text = self.field.read(cx).text.clone();
        if let Some(result)=self.finish_diagram(&text,cx) {
            match result { Ok(())=> { window.focus(&self.focus); self.note=None; }, Err(e)=> { self.note=Some(crate::charts::refusal(&e).into()); self.editing=true; window.focus(&self.field.focus_handle(cx)); } }
            cx.notify(); return;
        }
        if let Some((shape, row, col)) = self.edit_cell.take() {
            let before = self.active_shape(shape).and_then(|s| s.table.get(row)).and_then(|r| r.get(col)).map(|c| c.plain()).unwrap_or_default();
            if text != before {
                self.table_mutation(shape,|s|table_history::set_text(s,row,col,&text),cx);
            }
            window.focus(&self.focus);
            cx.notify();
            return;
        }
        let before = self.shape_mut().and_then(|s| s.text.as_ref().map(|t| t.plain())).unwrap_or_default();
        if text != before {
            self.checkpoint();
            if let Some(s) = self.shape_mut() {
                let t = s.text.get_or_insert_with(|| TextBody { scale: 1., ..Default::default() });
                let proto_p = t.paras.first().cloned().unwrap_or_default();
                let proto_r = proto_p.runs.first().cloned().unwrap_or_default();
                t.paras = text.split('\n').enumerate().map(|(i, line)| {
                    let mut p = t.paras.get(i).cloned().unwrap_or_else(|| proto_p.clone());
                    // An empty placeholder paragraph starts from what it inherits.
                    let r = p.runs.first().cloned().or_else(|| p.inherited.as_ref().map(|i| i.run())).unwrap_or_else(|| proto_r.clone());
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

    /// 切换: start the animation for the current slide (no-op for 无).
    fn begin_transition(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.show else { return };
        // A clip stops when its slide is left (and one played in the editor when the show starts).
        self.stop_media(cx);
        self.start_object_build(0,false,cx);
        self.schedule_advance(cx);
        self.rehearsal_enter(Some(i));
        let t = self.pres.slides.get(i).map(|s| s.transition).unwrap_or_default();
        if t.kind == TransitionKind::None {
            self.show_anim = None;
            return;
        }
        let dur = t.speed.clamp(0.15, 2.0);
        self.show_anim = Some((t.kind, Instant::now(), dur));
        cx.notify();
        // Drive frames until the animation ends (GPUI only repaints on notify).
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let done = this
                    .update(cx, |v, cx| {
                        let Some((_, started, dur)) = v.show_anim else { return true };
                        let p = started.elapsed().as_secs_f32() / dur;
                        cx.notify();
                        if p >= 1. {
                            v.show_anim = None;
                            return true;
                        }
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Keeps the 演讲者视图 clock ticking (one repaint per second).
    fn begin_presenter_clock(&mut self, cx: &mut Context<Self>) {
        self.presenter_clock=self.presenter_clock.wrapping_add(1);let generation=self.presenter_clock;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(1000)).await;
                let more = this
                    .update(cx, |v, cx| {
                        if v.show.is_none() || !v.presenter || v.presenter_clock!=generation {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn start_show(&mut self, from: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.show.is_some()||self.gradient_pending(cx)||self.smartart_pending(cx)||self.chart_editor_pending(cx)||self.master_mode_blocked(cx) {return;}
        self.end_edit(window,cx);if self.editing||self.pres.slides.is_empty() {return;}
        self.close_audience(cx);
        self.finish_curve_drag();
        self.clear_curve_mode();
        self.show = Some(self.first_visible(from.min(self.pres.slides.len() - 1)));
        self.show_started = Some(Instant::now());
        self.show_window = Some(window.window_handle());
        self.begin_transition(cx);
        self.show_fullscreen = !window.is_fullscreen();
        if self.show_fullscreen {
            window.toggle_fullscreen();
        }
        window.focus(&self.focus);
        cx.notify();
    }

    fn end_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let restore_focus=presenter::restore_focus_after_exit(self.show.is_some(),self.editing||self.has_focused_text_field(window,cx));
        self.close_audience(cx);self.clear_show_state();self.rehearsal_finish(cx);
        if self.show_fullscreen&&window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.show_fullscreen=false;
        if restore_focus {window.focus(&self.focus);}
        cx.notify();
    }

    fn has_focused_text_field(&self,window:&Window,cx:&App)->bool {
        self.field.read(cx).is_focused(window)||self.rich_focus().is_some_and(|f|f.is_focused(window))||self.ext_field_focused(window,cx)||self.notes.focus_handle(cx).is_focused(window)||self.has_focused_field(window,cx)
    }

    fn save_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        crate::compatibility::request(self,path,window,cx);
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.chart_editor.is_some(){if ev.keystroke.key=="escape"{self.chart_editor_escape(window,cx);}cx.stop_propagation();return;}
        if let Some(dialog)=&self.smartart_editor {let text_focused=dialog.text_focused(window,cx);if ev.keystroke.key=="escape"{if !text_focused{self.smartart_escape(window,cx);}cx.stop_propagation();return;}let text_input=text_focused&&ev.keystroke.key_char.is_some()&&!ev.keystroke.modifiers.platform&&!ev.keystroke.modifiers.control;if !text_input{cx.stop_propagation();}return;}
        if self.ext_modal() {self.ext_modal_key(&ev.keystroke.key,window,cx);return;}
        if self.link_dialog.is_some() {if ev.keystroke.key=="escape" {self.close_link(window,cx);cx.stop_propagation();}return;}
        if self.footer_dialog.is_some() {if ev.keystroke.key=="escape" {self.close_footer(window,cx);cx.stop_propagation();}return;}
        if self.gradient_dialog.is_some()||self.shadow_dialog.is_some() {if ev.keystroke.key=="escape" {if self.gradient_dialog.is_some() {self.close_gradient(window,cx);} else {self.close_shadow(window,cx);}cx.stop_propagation();}return;}
        let k = &ev.keystroke;
        let cmd = k.modifiers.platform || (cfg!(not(target_os = "macos")) && k.modifiers.control);
        if self.sorter && self.show.is_none() && !cmd && !self.editing && self.sorter_key(&k.key, window, cx) { cx.stop_propagation(); return; }
        if self.show.is_some() {
            if self.ink_key(&k.key, cmd, cx) { cx.stop_propagation(); return; }
            if k.key=="p" {
                    self.presenter = !self.presenter;
                    if self.presenter {
                        self.begin_presenter_clock(cx);
                    }
            } else if !self.navigate_show(&k.key,window,cx) {return;}
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if k.key=="f5" {self.start_show(0,window,cx);cx.stop_propagation();return;}
        if k.key=="f7" {crate::spell::open_dialog(self,window,cx);cx.stop_propagation();return;}
        if !presenter::shortcuts_allowed(self.editing,self.has_focused_text_field(window,cx)) {
            return;
        }
        let nudge = 12700 * if k.modifiers.shift { 10 } else { 1 };
        match (k.key.as_str(), cmd) {
            ("backspace" | "delete", false) if self.curve_mode => self.delete_curve_node(cx),
            ("backspace" | "delete", false) => self.delete_shape(cx),
            ("escape", false) if self.ext.thumb_menu.take().is_some() => cx.notify(),
            ("escape", false) if self.painter_on() => { self.ext.painter = None; cx.notify(); }
            ("escape", false) if self.drawing_path() => self.cancel_path_draw(cx),
            ("enter", false) if self.drawing_path() => self.finish_path_draw(cx),
            ("escape", false) => {
                if let Some(drag)=self.col_drag.take() {drag.cancel(&mut self.pres,&mut self.dirty);cx.notify();cx.stop_propagation();return;}
                if self.curve_drag.is_some() {
                    self.cancel_curve_drag(cx);
                    cx.stop_propagation();
                    return;
                }
                if self.curve_mode {
                    self.clear_curve_mode();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                // Esc leaves the current group first, then clears the selection, then leaves master view.
                if self.master_mode && self.group_stack.is_empty() && self.selected.is_none() {
                    self.close_master_view(window, cx);
                    cx.stop_propagation();
                    return;
                }
                self.group_stack.pop();
                self.clear_sel();
                self.cell_sel = None;
                cx.notify();
            }
            ("enter" | "f2", false) if self.selected.is_some() => self.begin_edit(window, cx),
            ("g", true) if k.modifiers.shift => self.ungroup_selected(cx),
            ("g", true) => self.group_selected(cx),
            ("a", true) => {
                let n = self.active_shapes().len();
                self.set_sel((0..n).collect());
                cx.notify();
            }
            ("z", true) if k.modifiers.shift => self.redo(cx),
            ("z", true) => self.undo(cx),
            ("y", true) => self.redo(cx),
            ("d", true) => self.duplicate_slide(cx),
            ("m", true) => self.new_slide(cx),
            ("k", true) if self.selected.is_some() => self.open_link_dialog(window, cx),
            (dir @ ("up" | "down" | "left" | "right"), false) => {
                if self.selected.is_some() {
                    self.checkpoint();
                    if let Some(s) = self.shape_mut() {
                        let (dx,dy)=match dir { "up" => (0,-nudge), "down" => (0,nudge), "left" => (-nudge,0), _ => (nudge,0) };
                        s.set_frame((s.x+dx,s.y+dy,s.w,s.h));
                    }
                    self.changed(cx);
                } else if !self.master_mode {
                    let n = self.pres.slides.len();
                    self.clear_curve_mode();
                    let current=if matches!(dir, "up" | "left") { self.current.saturating_sub(1) } else { (self.current + 1).min(n - 1) };
                    self.go_to_slide(current);
                    cx.notify();
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl crate::compatibility::CompatibleSave for SlidesView {
    fn save_report(&self, path: &std::path::Path) -> pureoffice_opc::compatibility::Report {
        let kind=FileKind::from_ext(path.extension().and_then(|e|e.to_str()).unwrap_or(""));
        self.pres.compatibility_report(kind)
    }

    type Extra=();
    fn saver_mut(&mut self) -> &mut crate::saving::Saver {&mut self.saver}
    fn edited(&mut self) -> &mut bool {&mut self.dirty}
    fn protection(&mut self) -> Option<&mut crate::crypt::ProtectionState> {Some(&mut self.protection)}

    fn copy_to_save(&mut self, path: &std::path::Path, cx: &mut Context<Self>) -> Option<crate::saving::Job<()>> {
        if self.gradient_pending(cx)||self.smartart_pending(cx)||self.chart_editor_pending(cx) {return None;}
        if self.finish_col_drag() {self.changed(cx);}
        self.finish_curve_drag();
        let kind = FileKind::from_ext(path.extension().and_then(|e| e.to_str()).unwrap_or(""));
        fn diagrams(shapes: &[Shape]) -> bool { shapes.iter().any(|s|matches!(s.kind,Kind::Chart|Kind::SmartArt) || diagrams(&s.children)) }
        if kind == FileKind::Ppt && self.pres.slides.iter().any(|s|diagrams(&s.shapes)) { self.note=Some("图表和 SmartArt 请另存为 .pptx / Save charts and SmartArt as .pptx".into()); return None; }
        self.note = None;
        let mut pres = self.pres.clone();
        Some(crate::saving::Job { kind, protection: Some(self.protection.clone()), build: Box::new(move || pres.save_as(kind).map(|b| (b, ()))) })
    }

    fn save_done(&mut self, path: PathBuf, _: (), _cx: &mut Context<Self>) {
        self.title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.path = Some(path);
    }

    fn save_failed(&mut self, e: &str, _cx: &mut Context<Self>) {
        self.note = Some(crate::localized_format!("保存失败：{}", "Save failed: {}", e).into());
    }
}

impl Focusable for SlidesView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.rich_focus().unwrap_or_else(|| if self.editing { self.field.focus_handle(cx) } else { self.focus.clone() })
    }
}

impl EventEmitter<DocViewEvent> for SlidesView {}

/// A file read and parsed: what [`SlidesView`] opens, made on any thread.
pub(crate) struct SlidesFile {
    path: PathBuf,
    opened: crate::crypt::OpenedBytes,
    kind: pureoffice_opc::FileKind,
    /// The presentation, whether it opens as a show, and what the import of
    /// another format left out.
    loaded: Result<(Presentation, bool, Option<Vec<String>>), String>,
}

impl SlidesFile {
    /// `Err`: the file could not be read.
    pub(crate) fn read(open: &DocOpen) -> Result<Self, String> {
        let (path, opened) = crate::office::read_docopen_file(open).map_err(|e| e.to_string())?;
        let bytes = opened.bytes.as_slice();
        let kind = opened.kind.unwrap_or_else(|| pureoffice_opc::sniff(bytes, path.extension().and_then(|e| e.to_str()).unwrap_or("")));
        let loaded = match kind {
            pureoffice_opc::FileKind::Ppt | pureoffice_opc::FileKind::Dps => pureoffice_slides::ppt::import(bytes).map(|pres| (pres, false, None)).map_err(|e| e.to_string()),
            pureoffice_opc::FileKind::Odp => pureoffice_slides::odp::import(bytes).map(|(pres, warnings)| (pres, false, Some(warnings))),
            pureoffice_opc::FileKind::Potx => Presentation::open(bytes).map(|mut pres| {
                pres.copy_from_template();
                (pres, false, None)
            }).map_err(|e| e.to_string()),
            k => Presentation::open(bytes).map(|pres| (pres, k == pureoffice_opc::FileKind::Ppsx, None)).map_err(|e| e.to_string()),
        };
        Ok(SlidesFile { path, opened, kind, loaded })
    }
}

fn blank_title() -> String { crate::settings::tr("演示文稿1", "Presentation 1").to_string() }

impl SlidesView {
    pub(crate) fn from_file(file: Result<SlidesFile, String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let SlidesFile { path: p, opened, kind, loaded } = match file {
            Ok(file) => file,
            Err(e) => { let mut v = Self::build(Presentation::new(), None, blank_title(), window, cx); v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into()); return v; }
        };
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(blank_title);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_string();
        let decrypted = opened.protected_origin.is_some();
        let converted = matches!(kind, pureoffice_opc::FileKind::Odp | pureoffice_opc::FileKind::Potx);
        let converted_title = || {
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Presentation".into());
            format!("{stem}.pptx")
        };
        match loaded {
            Ok((pres, show, warnings)) => {
                // .dps saves as .ppt (same format, PowerPoint's name).
                let keep = !converted && !ext.eq_ignore_ascii_case("dps");
                let title = if converted { converted_title() } else { name };
                let mut v = Self::build(pres, keep.then(|| p.clone()), title, window, cx);
                v.saver = crate::saving::Saver::opened(opened.fingerprint);
                v.protection = crate::crypt::ProtectionState::opened(opened.protected_origin.clone());
                if show {
                    v.show = Some(0);
                }
                if kind == pureoffice_opc::FileKind::Odp {
                    let mut note = vec![crate::settings::tr("兼容模式：ODP 已导入为新的 PPTX 副本，原文件不会被覆盖。", "Compatibility mode: ODP was imported as a new PPTX copy; the source will not be overwritten.").to_string()];
                    if let Some(warnings) = warnings {
                        note.extend(warnings.iter().take(8).cloned());
                        if warnings.len() > 8 {
                            note.push(format!("…and {} more import warnings", warnings.len() - 8));
                        }
                    }
                    v.note = Some(note.join(" · ").into());
                } else if kind == pureoffice_opc::FileKind::Potx {
                    v.note = Some(crate::settings::tr("模板已作为新演示文稿打开；原 POTX 不会被修改。", "Template opened as a new presentation copy; the original POTX is unchanged.").into());
                } else if decrypted {
                    v.note = Some(crate::crypt::opened_note().into());
                }
                v
            }
            Err(e) => {
                let title = if converted { converted_title() } else { name };
                let mut v = Self::build(Presentation::new(), None, title, window, cx);
                v.protection = crate::crypt::ProtectionState::opened(opened.protected_origin.clone());
                v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into());
                v
            }
        }
    }
}

impl DocView for SlidesView {
    const FAMILY: Family = Family::Slides;
    fn can_encrypt(&self, _cx: &App) -> bool {
        self.path.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()).is_none_or(|e| matches!(e.to_ascii_lowercase().as_str(), "pptx" | "pptm" | "potx" | "ppsx"))
    }
    fn encrypted(&self, _cx: &App) -> bool { self.protection.encrypted() }
    fn recovery_sensitive(&self, _cx: &App) -> bool { self.protection.sensitive() }
    fn set_password(&mut self, password: Option<String>, cx: &mut Context<Self>) {
        if self.protection.password() != password.as_deref() {
            self.protection.set_password(password);
            self.dirty = true;
            cx.emit(DocViewEvent::Changed);
            cx.notify();
        }
    }
    fn modal_open(&self, _cx: &App) -> bool { self.ext_modal()||self.saver.pending||self.gradient_dialog.is_some()||self.shadow_dialog.is_some()||self.link_dialog.is_some()||self.footer_dialog.is_some()||self.smartart_editor.is_some()||self.chart_editor.is_some()||self.show.is_some() }
    fn pending_editor_close(&mut self,window:&mut Window,cx:&mut Context<Self>)->bool{if let Some(dialog)=&mut self.smartart_editor{dialog.error=Some("Apply or cancel the SmartArt editor before closing this tab or window".into());window.focus(&self.focus);cx.notify();true}else if self.chart_editor_pending(cx){window.focus(&self.focus);true}else{false}}

    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let blank = blank_title;
        match open {
            DocOpen::File(_) | DocOpen::PreparedZip { .. } | DocOpen::DecryptedFile { .. } => Self::from_file(SlidesFile::read(open), window, cx),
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
        self.dirty || self.saver.unsaved()
    }

    fn saver(&self) -> Option<&crate::saving::Saver> { Some(&self.saver) }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saver.pending {return;}
        if self.gradient_pending(cx)||self.smartart_pending(cx)||self.chart_editor_pending(cx) {return;}
        self.end_edit(window, cx);
        if self.editing { return; }
        if !as_copy && self.saver.again() {return;}
        let protected_target=self.path.as_ref().is_some_and(|p|self.protection.is_protected_path(p)&&self.protection.output_password(FileKind::from_ext(p.extension().and_then(|e|e.to_str()).unwrap_or(""))).is_none());
        if !as_copy && !protected_target && let Some(p) = self.path.clone() {
            return self.save_to(p, window, cx);
        }
        let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
        let ext=if self.pres.has_macros() {"pptm"} else {"pptx"};
        let rx = crate::transfer::save_path(&format!("{stem}.{ext}"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let path = rx.await;
            this.update_in(cx, |v, window, cx| {
                if let Some(path)=path {v.save_to(path, window, cx);}
                crate::office::restore_editor_focus(window,cx.entity_id(),cx);
            }).ok();
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        if self.gradient_pending(cx)||self.smartart_pending(cx)||self.chart_editor_pending(cx) {return;}
        let history_allowed=history::command_allowed(
            self.show.is_some(),
            self.editing,
            self.has_focused_text_field(window,cx),
            self.ext_modal()||self.saver.pending||self.gradient_dialog.is_some()||self.shadow_dialog.is_some()||self.link_dialog.is_some()||self.footer_dialog.is_some()||self.smartart_editor.is_some()||self.chart_editor.is_some(),
        );
        match command {
            DocCommand::Undo if history_allowed=>self.undo(cx),
            DocCommand::Redo if history_allowed=>self.redo(cx),
            DocCommand::Find=>self.open_find(false,window,cx),
            DocCommand::Replace=>self.open_find(true,window,cx),
            DocCommand::ExportPdf=> {
                self.end_edit(window,cx); if self.editing { return; }
                let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
                crate::export_pdf::save(format!("{stem}.pdf"), self.path.clone(), crate::export_pdf::slides_doc(&self.pres), window, cx, |v: &mut Self, told| v.note = Some(told));
            }
            _=>{}
        }
    }

    /// 打印预览: the same paint ops as ExportPdf, as bytes.
    fn pdf_bytes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Vec<u8>> {
        if self.gradient_pending(cx)||self.smartart_pending(cx)||self.chart_editor_pending(cx) {return None;}
        self.end_edit(window,cx); if self.editing { return None; }
        pureoffice_core::pdf::render(&crate::export_pdf::slides_doc(&self.pres)).ok()
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ribbon=crate::ribbon::render(&ribbon::ribbon(),self,window,cx);
        // Ribbon clicks leave the keys with the slides (the caret, the notes,
        // else the canvas for ⌘M, ⌘D, Delete…), not with the shell around them.
        Some(div().relative().on_mouse_down(MouseButton::Left,cx.listener(|v,_,window,cx|if !window.default_prevented() {if !v.focus.contains_focused(window,cx) {window.focus(&v.focus);}window.prevent_default();})).child(ribbon).when(self.ext_modal()||self.gradient_dialog.is_some()||self.shadow_dialog.is_some()||self.link_dialog.is_some()||self.footer_dialog.is_some()||self.smartart_editor.is_some()||self.chart_editor.is_some(),|d|d.child(div().absolute().inset_0().bg(fluent::surface().opacity(0.5)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_scroll_wheel(|_,_,cx|cx.stop_propagation()))).into_any_element())
    }

    fn ribbon_look(&mut self) -> Option<crate::ribbon::Look> { Some(ribbon::ribbon().look(self)) }

    fn backup_snapshot(&self, _cx: &App) -> Option<crate::office::Snapshot> {
        if self.protection.sensitive() { return None; }
        let mut pres=self.col_drag.as_ref().map_or(&self.pres,|d|&d.before).clone();
        Some(Box::new(move||pres.save().ok()))
    }

    fn backup_ext(&self) -> &'static str {
        if self.pres.has_macros() {"pptm"} else {"pptx"}
    }

    fn status_items(&self, _cx: &App) -> Vec<SharedString> {
        let mut v: Vec<SharedString> = self.note.iter().cloned().collect();
        if self.master_mode {
            v.push(crate::settings::tr("母版视图", "Master view").into());
        } else {
            v.push(crate::localized_format!("幻灯片 第 {} 张，共 {} 张", "Slide {} of {}", self.current + 1, self.pres.slides.len()).into());
        }
        v
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        if self.pres.has_macros() {return "PPTM";}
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
        if self.show.is_some()||self.gradient_pending(cx)||self.smartart_pending(cx)||self.chart_editor_pending(cx) {return;}
        ribbon::ribbon().run(id, self, window, cx)
    }
}

impl Render for SlidesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let (sw, sh) = (self.pres.size.0 as f32, self.pres.size.1 as f32);
        // Slideshow: the slide fitted to the whole window on black.
        if let Some(i) = self.show {
            let slide=self.playback_frame(i,vp);
            if self.presenter {
                // 演讲者视图: current slide | notes + next preview + clock.
                let notes = self.pres.slides.get(i).map(|s| s.notes.clone()).unwrap_or_default();
                let next = (i + 1 < self.pres.slides.len()).then_some(i+1);
                let elapsed = self.show_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                let clock = format!("{:02}:{:02}", elapsed / 60, elapsed % 60);
                // The presenter slide fits the left 68%; the panel takes the rest.
                let s2 = (f32::from(vp.width) * 0.68 / sw).min(f32::from(vp.height) / sh);
                let (lw, lh) = (sw * s2, sh * s2);
                let left = div().flex_1().h_full().flex().items_center().justify_center().child(div().w(px(lw)).h(px(lh)).child(draw::playback(self, i, s2)))
                    .on_mouse_down(MouseButton::Left,cx.listener(|v,e:&MouseDownEvent,w,cx| {
                        w.focus(&v.focus);let vp=w.viewport_size();
                        // The slide fits the left 68% as drawn above: clips, buttons and links work there.
                        if v.show_object_click(e.position,size(vp.width*0.68,vp.height),w,cx) {return;}
                        v.navigate_show("right",w,cx);
                    }));
                let mut right = div().w(px(f32::from(vp.width) * 0.32)).h_full().flex().flex_col().gap(px(12.)).p(px(18.)).bg(rgb(0x1E1E1E));
                right = right
                    .child(div().text_size(px(26.)).text_color(gpui::white()).child(clock))
                    .child(div().text_size(px(13.)).text_color(rgb(0xAAAAAA)).child(if self.audience.is_some() {crate::settings::tr("独立放映窗口 · Esc 结束", "Separate output · Esc to end")} else {crate::settings::tr("演讲者视图 · 按 P 退出", "Presenter view · press P to exit")}))
                    .child(div().flex().flex_wrap().gap(px(4.))
                        .child(presenter_button("presenter-prev",crate::settings::tr("上一张","Previous")).on_click(cx.listener(|v,_,w,cx| {v.navigate_show("left",w,cx);})))
                        .child(presenter_button("presenter-next",crate::settings::tr("下一张","Next")).on_click(cx.listener(|v,_,w,cx| {v.navigate_show("right",w,cx);})))
                        .child(presenter_button("presenter-end",crate::settings::tr("结束放映","End show")).on_click(cx.listener(|v,_,w,cx|v.end_show(w,cx)))))
                    .child(div().id("presenter-notes").flex_1().min_h_0().overflow_y_scroll().text_size(px(15.)).line_height(px(22.)).text_color(gpui::white()).child(if notes.is_empty() { crate::settings::tr("此页没有备注", "No notes for this slide").to_string() } else { notes }))
                    .child(div().text_size(px(12.)).text_color(rgb(0xAAAAAA)).child(crate::settings::tr("下一张", "Next slide")))
                    .children(next.map(|nx| {
                        let s2 = (f32::from(vp.width) * 0.28) / sw;
                        div().w(px(sw * s2)).h(px(sh * s2)).child(draw::slide(self, nx, s2, false))
                    }));
                let presenter = div().size_full().bg(gpui::black()).flex().child(left).child(right);
                return div()
                    .size_full()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .child(deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(div().occlude().w(vp.width).h(vp.height).child(presenter))).with_priority(10))
                    .into_any_element();
            }
            let fit = (f32::from(vp.width) / sw).min(f32::from(vp.height) / sh);
            let overlay = self.ink_overlay(i, sw * fit, sh * fit);
            let toolbar = self.show_toolbar(cx);
            let show = div()
                .size_full()
                .relative()
                .bg(gpui::black())
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, cx.listener(|v, e: &MouseDownEvent, window, cx| {
                    if v.ink_down(e.position, window.viewport_size(), cx) {return;}
                    if v.show_object_click(e.position, window.viewport_size(), window, cx) {return;}
                    v.navigate_show("right",window,cx);
                }))
                .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, window, cx| v.ink_move(e.position, window.viewport_size(), cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| v.ink_up()))
                .child(div().relative().child(slide).child(overlay))
                .child(toolbar);
            return div()
                .size_full()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                // ⌘P is 打印 in the window keymap, which runs before key
                // listeners; during the show it picks the pen instead.
                .on_action(cx.listener(|v, _: &crate::office::PrintDoc, _, cx| v.set_show_tool(ink::Tool::Pen, cx)))
                .child(deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(div().occlude().w(vp.width).h(vp.height).child(show))).with_priority(10))
                .into_any_element();
        }
        // Canvas scale: fit the slide in the pane with a margin.
        let pane_w = f32::from(vp.width) - RAIL_W - 64. - if self.animation.pane {280.}else{0.} - self.ext_side_w();
        let pane_h = f32::from(vp.height) - crate::ribbon::TOTAL_H - 40. - 26. - 64. - NOTES_H;
        self.scale = (pane_w / sw).min(pane_h / sh).max(0.00001);
        let scale = self.scale;
        let n = self.pres.slides.len();
        let current=self.current.min(n-1);if current!=self.current {self.current=current;self.clear_animation_selection();}
        if self.notes_for != Some(self.current) {
            let t = self.pres.slides[self.current].notes.clone();
            self.notes.update(cx, |f, cx| f.set_text(&t, cx));
            self.notes_for = Some(self.current);
        }
        let accent = fluent::accent(Family::Slides);
        let mut thumbs: Vec<AnyElement> = vec![];
        if self.master_mode {
            let pages = self.master_pages();
            let mut master_no = 0usize;
            let mut layout_no = 0usize;
            for (page_ix, (part, name, is_master)) in pages.into_iter().enumerate() {
                let ts = (THUMB_W - 32.) / sw;
                if is_master { master_no += 1; layout_no = 0; } else { layout_no += 1; }
                let label = if is_master {
                    crate::localized_format!("母版 {}", "Master {}", master_no)
                } else if name.is_empty() {
                    crate::localized_format!("版式 {}", "Layout {}", layout_no)
                } else {
                    name
                };
                let on = self.master_part.as_deref() == Some(part.as_str());
                let click_part = part.clone();
                let preview = draw::master(self, &part, ts, false);
                thumbs.push(div()
                    .id(("master-thumb", page_ix))
                    .flex()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(6.))
                    .when(!is_master, |d| d.pl(px(10.)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.end_edit(window, cx);
                        if v.editing { return; }
                        v.select_master_part(&click_part, cx);
                        window.focus(&v.focus);
                    }))
                    .child(div().w(px(34.)).text_size(px(11.)).text_color(if on { accent } else { fluent::text_secondary() }).child(label))
                    .child(div().rounded(px(4.)).border_2().border_color(if on { accent } else { gpui::transparent_black() }).child(div().border_1().border_color(fluent::divider()).child(preview)))
                    .into_any_element());
            }
        } else {
            // Only the thumbnails in sight are drawn, with room for the others.
            let heights = self.thumb_heights(window);
            let near = crate::ui::in_sight(&heights, 6., 0., -f32::from(self.rail_scroll.offset().y), vp.height.into());
            let room = |h: &[f32]| div().h(px(h.iter().sum())).into_any_element();
            thumbs = near.clone()
                .map(|i| {
                    let ts = THUMB_W / sw;
                    let on = i == self.current;
                    div()
                        .id(("slide-thumb", i))
                        .debug_selector(move || format!("slide-thumb-{i}"))
                        .flex()
                        .gap(px(6.))
                        .px(px(8.))
                        .py(px(6.))
                        .cursor_pointer()
                        .on_click(cx.listener(move |v, _, window, cx| {
                            v.end_edit(window, cx);
                            if v.editing { return; }
                            v.go_to_slide(i);
                            v.clear_sel();
                            window.focus(&v.focus);
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |v, ev: &MouseDownEvent, window, cx| { cx.stop_propagation(); v.open_thumb_menu(i, ev.position, window, cx) }))
                        .child(div().w(px(18.)).text_size(px(11.)).text_color(if on { accent } else { fluent::text_secondary() }).when(self.pres.slides[i].hidden, |d| d.line_through()).child((i + 1).to_string()))
                        .child(div().rounded(px(4.)).border_2().border_color(if on { accent } else { gpui::transparent_black() }).child(div().border_1().border_color(fluent::divider()).when(self.pres.slides[i].hidden, |d| d.opacity(0.45)).child(draw::slide(self, i, ts, false))))
                        .into_any_element()
                })
                .collect();
            if self.has_sections() {
                let header = |i: usize, name: String| div().id(("slide-section", i)).px(px(10.)).pt(px(8.)).pb(px(2.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(fluent::text_secondary()).truncate().child(name).into_any_element();
                let mut out = Vec::with_capacity(thumbs.len() + 4);
                for (i, t) in near.clone().zip(std::mem::take(&mut thumbs)) {
                    match &self.pres.slides[i].section {
                        Some((name, _)) => out.push(header(i, name.clone())),
                        None if i == 0 => out.push(header(i, crate::settings::tr("默认节", "Default section").into())),
                        None => {}
                    }
                    out.push(t);
                }
                thumbs = out;
            }
            thumbs.insert(0, room(&heights[..near.start]));
            thumbs.push(room(&heights[near.end..]));
        }
        let close_master = div()
            .id("close-master-view")
            .mx(px(8.))
            .my(px(4.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(4.))
            .bg(accent.opacity(0.10))
            .text_size(px(12.))
            .text_color(accent)
            .cursor_pointer()
            .child(crate::settings::tr("关闭母版视图", "Close Master View"))
            .on_click(cx.listener(|v, _, window, cx| v.close_master_view(window, cx)));
        let rail = div().id("slide-rail").track_scroll(&self.rail_scroll).w(px(RAIL_W)).h_full().flex_none().overflow_y_scroll().bg(fluent::window_bg()).border_r_1().border_color(fluent::divider()).py(px(6.)).when(self.master_mode, |d| d.child(close_master)).children(thumbs);
        // The canvas with selection chrome.
        let master_part = self.master_part.clone();
        let mut canvas = if self.master_mode {
            if let Some(part) = master_part.as_deref() {
                div().relative().shadow_lg().child(draw::master(self, part, scale, true))
            } else {
                div().relative().shadow_lg().child(draw::slide(self, self.current, scale, true))
            }
        } else {
            div().relative().shadow_lg().child(draw::slide(self, self.current, scale, true))
        };
        if let Some(el) = self.spell_layer() { canvas = canvas.child(el); }
        for (ix, sel) in self
            .sel_ixs()
            .into_iter()
            .filter_map(|i| self.active_shape(i).map(|s| (i, s)))
            .collect::<Vec<_>>()
        {
            let (x, y, w, h) = (sel.x as f32 * scale, sel.y as f32 * scale, sel.w as f32 * scale, sel.h as f32 * scale);
            let primary = self.selected == Some(ix);
            canvas = canvas.child(div().absolute().left(px(x - 1.)).top(px(y - 1.)).w(px(w + 2.)).h(px(h + 2.)).border(px(if primary { 1. } else { 1.5 })).border_color(accent));
        }
        if let Some((a, b)) = self.marquee {
            let (x0, y0) = (f32::from(a.x.min(b.x)), f32::from(a.y.min(b.y)));
            let (x1, y1) = (f32::from(a.x.max(b.x)), f32::from(a.y.max(b.y)));
            canvas = canvas.child(div().absolute().left(px(x0)).top(px(y0)).w(px((x1 - x0).max(1.))).h(px((y1 - y0).max(1.))).bg(accent.opacity(0.12)).border_1().border_color(accent));
        }
        canvas = self.ext_canvas(canvas, window, cx);
        let mut rich_overlay = if self.rich.is_some() { self.rich_overlay(window, cx) } else { None };
        if let Some(sel) = self.selected.and_then(|i| self.active_shape(i)) {
            let (x, y, w, h) = (sel.x as f32 * scale, sel.y as f32 * scale, sel.w as f32 * scale, sel.h as f32 * scale);
            // 旋转手柄: a small circle above the selection top edge.
            let (rx, ry) = Self::rotate_handle(sel, scale);
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px(rx - HANDLE / 2.))
                    .top(px(ry - HANDLE / 2.))
                    .size(px(HANDLE))
                    .rounded(px(HANDLE / 2.))
                    .bg(gpui::white())
                    .border_1()
                    .border_color(accent)
                    .cursor(CursorStyle::PointingHand),
            );
            canvas = canvas.child(div().absolute().left(px(x + w - HANDLE / 2.)).top(px(y + h - HANDLE / 2.)).size(px(HANDLE)).bg(gpui::white()).border_1().border_color(accent).cursor(CursorStyle::ResizeUpLeftDownRight));
            if self.editing && let Some((_, er, ec)) = self.edit_cell {
                let (cx0,cy0,cw,ch)=sel.cell_rect(er,ec).unwrap_or((sel.x,sel.y,sel.w,sel.h));let (cx0,cy0,cw,ch)=(cx0 as f32*scale,cy0 as f32*scale,cw as f32*scale,ch as f32*scale);
                canvas = canvas.child(div().absolute().left(px(cx0)).top(px(cy0)).w(px(cw)).h(px(ch)).p(px(4.)).bg(gpui::white().opacity(0.97)).border_2().border_color(accent).child(self.field.clone()));
            } else if self.rich.is_some() {
                if let Some(overlay) = rich_overlay.take() { canvas = canvas.child(overlay); }
            } else if self.editing {
                let t = sel.text.as_ref();
                let size = t.and_then(|t| t.paras.first().map(|p| p.runs.first().and_then(|r| r.size).unwrap_or(p.def_size))).unwrap_or(18.) * pureoffice_slides::EMU_PER_PT as f32 * scale;
                self.field.update(cx, |f, _| {
                    f.size = size.max(8.);
                    f.line_height = size.max(8.) * 1.25;
                });
                canvas = canvas.child(div().absolute().left(px(x)).top(px(y)).w(px(w.max(80.))).min_h(px(h)).p(px(6.)).bg(gpui::white().opacity(0.96)).border_2().border_color(accent).child(self.field.clone()));
            }
        }
        if self.curve_mode
            && let Some(sel) = self.selected.and_then(|i| self.active_shape(i))
            && let Some(g) = &sel.freeform
        {
            let guides = freeform::guides(g, sel, scale);
            canvas = canvas.child(gpui::canvas(|_, _, _| {}, move |b, _, window, _| {
                let mut p = PathBuilder::stroke(px(1.));
                for (a, z) in guides {
                    p.move_to(point(b.origin.x + px(a.0), b.origin.y + px(a.1)));
                    p.line_to(point(b.origin.x + px(z.0), b.origin.y + px(z.1)));
                }
                if let Ok(path) = p.build() { window.paint_path(path, accent); }
            }).absolute().top_0().left_0().size_full());
            for (h, (x, y)) in freeform::handles(g, sel, scale) {
                let size = HANDLE;
                let selected = self.curve_handle.is_some_and(|selected| (selected.path, selected.segment, selected.point) == (h.path, h.segment, h.point));
                let mut el = div().absolute().left(px(x - size / 2.)).top(px(y - size / 2.)).size(px(size)).bg(if selected { accent } else { gpui::white() }).border_1().border_color(accent);
                if !h.control { el = el.rounded(px(size / 2.)); }
                canvas = canvas.child(el);
            }
        }
        let origin = self.ext.canvas_origin.clone();
        let (o1, o2, o3) = (origin.clone(), origin.clone(), origin);
        let canvas = canvas
            .child(canvas_probe(o1))
            .debug_selector(|| "slide-canvas".into())
            .when(self.painter_on(), |d| d.cursor(CursorStyle::PointingHand))
            .on_mouse_down(MouseButton::Right, cx.listener(|v, ev: &MouseDownEvent, _, cx| v.spell_right_click(ev, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                let o = o2.get();
                let (mx, my) = (f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y));
                let s = v.scale;
                if v.curve_mode {
                    if let Some(shape) = v.selected.and_then(|i| v.active_shape(i)).cloned()
                        && let Some(g) = &shape.freeform
                    {
                        let handle = freeform::hit(g, &shape, s, (mx, my), HANDLE * 1.6);
                        if let Some(handle) = handle {
                            v.end_edit(window, cx);
                            if v.editing { return; }
                            v.curve_handle = Some(handle);
                            v.curve_drag = Some(freeform::Drag { before: v.pres.clone(), was_dirty: v.dirty, handle });
                            window.focus(&v.focus);
                        } else {
                            let local = freeform::inverse_point(&shape, (mx, my), s);
                            if local.0 < 0. || local.0 > 1. || local.1 < 0. || local.1 > 1. {
                                v.clear_curve_mode();
                            } else {
                                v.curve_handle = None;
                                window.focus(&v.focus);
                                cx.notify();
                                return;
                            }
                        }
                        if v.curve_mode {
                            window.focus(&v.focus);
                            cx.notify();
                            return;
                        }
                    }
                    if v.curve_mode {
                        v.note = Some(crate::settings::tr("此自定义形状的曲线格式暂不支持编辑", "This custom curve format is not supported for editing").into());
                        cx.notify();
                        return;
                    }
                }
                // The 旋转手柄 (a circle above the selection) first.
                if let Some(shape) = v.selected.and_then(|i| v.active_shape(i)).cloned() {
                    let (rx, ry) = Self::rotate_handle(&shape, s);
                    if (mx - rx).powi(2) + (my - ry).powi(2) <= (HANDLE * 1.6).powi(2) {
                        v.end_edit(window,cx); if v.editing { return; }
                        v.checkpoint();
                        v.drag = Some(Drag::rotation(&shape,s,o,ev.position));
                        window.focus(&v.focus);
                        return;
                    }
                }
                // The resize handle of the current selection.
                if let Some((sx, sy, sw, sh)) = v.selected.and_then(|i| v.active_shape(i)).map(|t| (t.x, t.y, t.w, t.h)) {
                    let (hx, hy) = ((sx + sw) as f32 * s, (sy + sh) as f32 * s);
                    if (mx - hx).abs() <= HANDLE && (my - hy).abs() <= HANDLE {
                        v.end_edit(window,cx); if v.editing { return; }
                        v.checkpoint();
                        v.drag = Some(Drag::Resize { start: ev.position, orig: (sw, sh) });
                        return;
                    }
                }
                let (ex, ey) = ((mx / s) as i64, (my / s) as i64);
                let tol = (6. / s) as i64;
                if v.drawing_path() { v.path_click((ex, ey), ev.click_count, cx); return; }
                // A 表格: column edges resize, cells select (before the shape hit).
                if !v.master_mode && let Some((row, col, edge)) = v.table_hit(ex, ey) {
                    let (id, cols) = v
                        .selected
                        .and_then(|i| v.active_shape(i))
                        .map(|s| (s.id, s.table.iter().map(|r| r.len()).max().unwrap_or(1).max(1)))
                        .unwrap_or((0, 1));
                    if let Some(c) = edge {
                        v.end_edit(window,cx);if v.editing {return;}
                        v.tcell = (row, col);
                        let mut path=v.group_stack.clone();path.push(v.selected.unwrap());v.col_drag=table_history::Drag::new(&v.pres,v.dirty,v.current,path,c,f32::from(ev.position.x),v.scale);
                        window.focus(&v.focus);
                        return;
                    }
                    if v.editing {
                        // Inside the cell being edited, the field takes the click.
                        if let Some((at, er, ec)) = v.edit_cell && v.selected == Some(at) && v.active_shape(at).and_then(|s| s.cell_anchor(row, col)) == Some((er, ec)) { return; }
                        v.end_edit(window, cx);
                        if v.editing { return; }
                    }
                    v.tcell = (row, col);
                    let (r0,c0)=if ev.modifiers.shift {v.cell_sel.filter(|s|s.0==id).map(|s|(s.1,s.2)).unwrap_or((row,col))}else{(row,col)};
                    v.cell_sel = Some((id, r0, c0, row, col));
                    v.cell_drag = true;
                    v.extra_sel.clear();
                    if ev.click_count >= 2 {
                        let at = v.selected.unwrap();
                        v.begin_table_cell(at, row, col, window, cx);
                        return;
                    }
                    let _ = cols;
                    window.focus(&v.focus);
                    cx.notify();
                    return;
                }
                let hit = v.active_shapes().iter().rposition(|sh| {
                    if sh.hidden {return false;}
                    if sh.kind==Kind::Shape&&sh.rot.rem_euclid(360.).abs()>0.01 {
                        let (x,y)=freeform::inverse_point(sh,(mx,my),s);let (tx,ty)=(tol as f32/sh.w.max(1) as f32,tol as f32/sh.h.max(1) as f32);
                        x>=-tx&&x<=1.+tx&&y>=-ty&&y<=1.+ty
                    } else {ex>=sh.x-tol&&ex<=sh.x+sh.w+tol&&ey>=sh.y-tol&&ey<=sh.y+sh.h+tol}
                });
                // 格式刷: the click paints the shape under it.
                if v.painter_on() && let Some(i) = hit {
                    v.end_edit(window, cx); if v.editing { return; }
                    if v.paint_shape(i, cx) { window.focus(&v.focus); return; }
                }
                if let (Some(i), true) = (hit, ev.modifiers.shift) {
                    v.end_edit(window, cx);
                    if v.editing { return; }
                    v.toggle_sel(i);
                    window.focus(&v.focus);
                    cx.notify();
                    return;
                }
                if v.editing && hit == v.selected {
                    return;
                }
                v.end_edit(window, cx);
                if v.editing { return; }
                if hit.is_none() {
                    // An empty spot starts a 框选.
                    v.clear_sel();
                    v.marquee = Some((ev.position, ev.position));
                    v.marquee_origin = (f32::from(o.x), f32::from(o.y));
                    window.focus(&v.focus);
                    cx.notify();
                    return;
                }
                v.extra_sel.clear();
                v.cell_sel = None;
                v.clear_curve_mode();
                v.selected = hit;
                if let Some(sh) = hit.and_then(|i| v.active_shape(i)) {
                    if ev.click_count >= 2 {
                        let kind = sh.kind.clone();
                        let at = hit.unwrap();
                        if kind == Kind::Group && v.active_shape(at).is_some_and(|s|s.diagram_parts.is_none()) {
                            v.clear_curve_mode();
                            v.group_stack.push(at);
                            v.clear_sel();
                            v.cell_sel = None;
                            cx.notify();
                            return;
                        }
                        if kind == Kind::Table && !v.master_mode {
                            let (row,col)=sh.cell_at(ex,ey).unwrap_or((0,0));
                            v.begin_table_cell(at, row, col, window, cx);
                        } else {
                            v.begin_edit_at((mx, my), window, cx);
                        }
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
                if v.guide_drag_move(ev.position, o3.get(), cx) { return; }
                if let Some(handle) = v.curve_drag.as_ref().map(|d| d.handle) {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        v.finish_curve_drag();
                        cx.notify();
                        return;
                    }
                    let o = o3.get();
                    let (mx, my) = (f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y));
                    let scale = v.scale;
                    let moved = if let Some(sh) = v.shape_mut() {
                        let pos = freeform::inverse_point(sh, (mx, my), scale);
                        let moved = sh.freeform.as_mut().is_some_and(|g| g.move_handle(handle, pos));
                        if moved { sh.restyled = true; sh.dirty = true; }
                        moved
                    } else { false };
                    if moved { v.note = None; v.changed(cx); }
                    return;
                }
                if v.cell_drag
                    && let (Some(sel), Some(sh)) = (v.cell_sel, v.selected.and_then(|i| v.active_shape(i)).cloned())
                {
                    let o = o3.get();
                    let (mx, my) = (f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y));
                    let (ex, ey) = ((mx / v.scale) as i64, (my / v.scale) as i64);
                    let ex=ex.clamp(sh.x,sh.x+sh.w.max(0));let ey=ey.clamp(sh.y,sh.y+sh.h.max(0));let (r1,c1)=sh.cell_at(ex,ey).unwrap_or((sel.1,sel.2));
                    if sel.3 != r1 || sel.4 != c1 {
                        v.cell_sel = Some((sel.0, sel.1, sel.2, r1, c1));
                        v.tcell = (r1, c1);
                        cx.notify();
                    }
                    return;
                }
                if let Some(drag)=v.col_drag.as_ref() {
                    if ev.pressed_button!=Some(MouseButton::Left) {if v.finish_col_drag() {v.changed(cx);}return;}
                    if drag.update(&mut v.pres,f32::from(ev.position.x)) {cx.notify();}
                    return;
                }
                if let Some((start, _)) = v.marquee {
                    v.marquee = Some((start, ev.position));
                    cx.notify();
                    return;
                }
                let Some(d) = v.drag else { return };
                if ev.pressed_button != Some(MouseButton::Left) { v.drag = None; return; }
                let s = v.scale;
                let snap = v.snapper();
                let Some(sh) = v.shape_mut() else { return };
                match d {
                    Drag::Move { start, orig } => {
                        // 参考线 / 网格: edges or centre snap; ⌥ moves freely.
                        let (x,y)=snap.apply(orig.0 + (f32::from(ev.position.x - start.x) / s) as i64,orig.1 + (f32::from(ev.position.y - start.y) / s) as i64,sh.w,sh.h,ev.modifiers.alt);
                        let frame=(x,y,sh.w,sh.h);sh.set_frame(frame);
                    }
                    Drag::Resize { start, orig } => {
                        let frame=(sh.x,sh.y,(orig.0 + (f32::from(ev.position.x - start.x) / s) as i64).max(12700 * 4),(orig.1 + (f32::from(ev.position.y - start.y) / s) as i64).max(12700 * 4));sh.set_frame(frame);
                    }
                    Drag::Rotate {..} => sh.rot=d.degrees(ev.position,ev.modifiers.shift).unwrap_or(sh.rot),
                }
                sh.dirty = true;
                v.changed(cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, ev: &MouseUpEvent, _, cx| {
                if v.guide_drop(ev.position, v.ext.canvas_origin.get(), cx) { return; }
                if v.curve_drag.is_some() { v.finish_curve_drag(); cx.notify(); return; }
                if let Some((a, b)) = v.marquee.take() {
                    // 框选: everything the rubber band touches.
                    let (ox, oy) = v.marquee_origin;
                    let (x0, y0) = (f32::from(a.x.min(b.x)) - ox, f32::from(a.y.min(b.y)) - oy);
                    let (x1, y1) = (f32::from(a.x.max(b.x)) - ox, f32::from(a.y.max(b.y)) - oy);
                    if (x1 - x0).abs() > 3. && (y1 - y0).abs() > 3. {
                        let s = v.scale.max(1e-9);
                        let (ex0, ey0, ex1, ey1) = ((x0 / s) as i64, (y0 / s) as i64, (x1 / s) as i64, (y1 / s) as i64);
                        let hits: Vec<usize> = v
                            .active_shapes()
                            .iter()
                            .enumerate()
                            .filter(|(_, sh)| sh.x < ex1 && sh.x + sh.w > ex0 && sh.y < ey1 && sh.y + sh.h > ey0)
                            .map(|(i, _)| i)
                            .collect();
                        v.set_sel(hits);
                    }
                    cx.notify();
                    return;
                }
                let _ = ev;
                v.cell_drag = false;
                if v.col_drag.is_some() {
                    if v.finish_col_drag() {v.changed(cx);}
                    cx.notify();
                    return;
                }
                if v.drag.take().is_some() {
                    // A click without movement leaves an empty undo step; drop it.
                    let master_same = v.active_master_part().is_none_or(|part| v.undo.last().is_some_and(|u| u.pkg.text(part) == v.pres.pkg.text(part)));
                    if master_same && v.undo.last().is_some_and(|u| u.slides.len() == v.pres.slides.len() && slides_equal(&u.slides, &v.pres.slides)) {
                        v.undo.pop();
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|v, ev: &MouseUpEvent, _, cx| {
                if v.guide_drop(ev.position, v.ext.canvas_origin.get(), cx) { return; }
                if v.finish_col_drag() {v.changed(cx);}
                if v.curve_drag.is_some() { v.finish_curve_drag(); cx.notify(); }
            }));
        if self.sorter && !self.master_mode {
            let sorter = self.sorter_el(cx);
            return div().size_full().flex().track_focus(&self.focus).key_context("Slides").on_key_down(cx.listener(Self::on_key)).relative().child(sorter).into_any_element();
        }
        div()
            .size_full()
            .flex()
            .track_focus(&self.focus)
            .key_context("Slides")
            .on_key_down(cx.listener(Self::on_key))
            .relative()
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
                            .when(!self.master_mode, |d| d.cursor_text().on_click(cx.listener(|v, _, window, cx| window.focus(&v.notes.focus_handle(cx)))).child(self.notes.clone()))
                            .when(self.master_mode, |d| d.flex().items_center().text_size(px(13.)).text_color(fluent::text_secondary()).child(crate::settings::tr("母版视图：这里的更改会影响使用此母版或版式的幻灯片", "Master view: changes here affect slides using this master or layout"))),
                    ),
            )
            .when(self.animation.pane,|d|d.child(self.animation_pane(cx)))
            .children(self.ext_panes(window,cx))
            .when(self.gradient_dialog.is_some(),|d|d.child(self.gradient_dialog_el(cx)))
            .when(self.shadow_dialog.is_some(),|d|d.child(self.shadow_dialog_el(cx)))
            .when(self.link_dialog.is_some(),|d|d.child(self.link_dialog_el(cx)))
            .when(self.footer_dialog.is_some(),|d|d.child(self.footer_dialog_el(cx)))
            .when(self.smartart_editor.is_some(),|d|d.child(self.smartart_editor_el(window,cx)))
            .when(self.chart_editor.is_some(),|d|d.child(self.chart_editor_el(window,cx)))
            .children(self.ext_layers(window,cx))
            .into_any_element()
    }
}

fn slides_equal(a: &[Shared<Slide>], b: &[Shared<Slide>]) -> bool {
    fn shape_equal(p: &Shape, q: &Shape) -> bool {
        (p.x, p.y, p.w, p.h) == (q.x, q.y, q.w, q.h)
            && p.text == q.text && p.fill == q.fill && p.line == q.line && p.rot == q.rot
            && p.table==q.table&&p.table_cols==q.table_cols&&p.table_rows==q.table_rows&&p.table_cells==q.table_cells&&p.table_losses==q.table_losses
            && p.fill_grad==q.fill_grad&&p.shadow==q.shadow&&p.shadow_changed==q.shadow_changed&&p.flip_h==q.flip_h&&p.flip_v==q.flip_v
            && p.smart_art==q.smart_art&&p.diagram_parts.as_ref().and_then(|parts|parts.foreign_text.as_ref())==q.diagram_parts.as_ref().and_then(|parts|parts.foreign_text.as_ref())
            && p.path == q.path && p.freeform == q.freeform && p.children.len() == q.children.len()
            && p.children.iter().zip(&q.children).all(|(a, b)| shape_equal(a, b))
    }
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Shared::same(x, y) || x.animations.effects==y.animations.effects&&x.animations.warnings==y.animations.warnings&&x.shapes.len() == y.shapes.len() && x.shapes.iter().zip(&y.shapes).all(|(p, q)| shape_equal(p, q)))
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

/// A button on the presenter view's dark panel.
fn presenter_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div().id(id).h(px(32.)).px(px(14.)).flex().items_center().rounded(px(4.)).cursor_pointer().text_size(px(13.)).text_color(gpui::white()).bg(hsla(0., 0., 1., 0.1)).hover(|s| s.bg(hsla(0., 0., 1., 0.18))).active(|s| s.bg(hsla(0., 0., 1., 0.24))).child(label)
}

#[cfg(test)]
mod rotation_tests {
    use super::Drag;
    use gpui::{point, px};
    use pureoffice_slides::Shape;
    #[test]
    fn rotation_drag_uses_window_coordinates_at_any_canvas_origin() {
        let mut shape=Shape::new(1,"Text","rect",(100,100,200,100));
        for origin in [point(px(0.),px(0.)),point(px(300.),px(200.))] {for scale in [1.,0.6] {for angle in [0_f32,90.,270.] {
            shape.rot=angle;
            let center=origin+point(px(200.*scale),px(150.*scale));
            let at=|a:f32|center+point(px(a.to_radians().sin()*70.),px(-a.to_radians().cos()*70.));
            let drag=Drag::rotation(&shape,scale,origin,at(angle));
            assert!((drag.degrees(at(angle+45.),false).unwrap()-(angle+45.).rem_euclid(360.)).abs()<0.001);
            assert!((drag.degrees(at(angle+43.),true).unwrap()-(angle+45.).rem_euclid(360.)).abs()<0.001);
        }}}
    }
}

#[cfg(test)]
mod rail_tests {
    use super::SlidesView;
    use gpui::{TestAppContext, VisualTestContext, point, px, size};

    /// The rail draws the thumbnails in sight, where drawing all of them put
    /// them: under 节 headers, and once slides are gone from under the view.
    #[gpui::test]
    fn the_rail_draws_the_thumbnails_in_sight(cx: &mut TestAppContext) {
        let mut pres = pureoffice_slides::Presentation::new();
        for _ in 1..120 { pres.add_slide(None, None); }
        for i in [3, 4, 40, 41, 42, 90] { pres.set_section(i, Some("Part")); }
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(pres, None, "rail".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(800.)));
        let draw = |cx: &mut VisualTestContext| cx.update(|window, app| window.draw(app).clear());
        let check = |cx: &mut VisualTestContext, top: f32| {
            draw(cx);
            let (heights, rail, offset) = view.update_in(cx, |v, window, _| (v.thumb_heights(window), v.rail_scroll.bounds(), f32::from(v.rail_scroll.offset().y)));
            let (mut bottom, mut drawn) = (f32::from(rail.top()) + 6. + offset, 0);
            for (i, h) in heights.iter().enumerate() {
                bottom += h;
                // Bounds of slides an earlier frame drew stay listed.
                let at = cx.debug_bounds(Box::leak(format!("slide-thumb-{i}").into_boxed_str()));
                let here = at.is_some_and(|at| (f32::from(at.bottom()) - bottom).abs() < 1.5);
                drawn += here as usize;
                assert!(here || bottom <= f32::from(rail.top()) || bottom - h >= f32::from(rail.bottom()), "slide {i} at {top}: {at:?}, not {bottom}");
            }
            assert!((5..16).contains(&drawn), "{drawn} at {top}");
            view.update(cx, |v, _| f32::from(v.rail_scroll.max_offset().height))
        };
        let end = check(cx, 0.);
        assert!(end > 120. * 100.);
        for top in [150., 400., 4300., 9700., end] {
            view.update(cx, |v, cx| { v.rail_scroll.set_offset(point(px(0.), px(-top))); cx.notify(); });
            assert_eq!(check(cx, top), end, "the rail is as long wherever it is");
        }
        view.update(cx, |v, cx| { v.pres.slides.truncate(30); cx.notify(); });
        assert!(check(cx, end) < end);
    }
}
