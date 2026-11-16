//! `DocView` for [`WriterView`]: how the office shell opens, titles, saves and
//! backs up a writing-mode document, plus the dialog results and the
//! `writer::*` / `editor::*` action handlers the shell's menus dispatch.
//!
//! Kept apart from `mod.rs` so the view stays a view: everything here is
//! plumbing between `office::{DocOpen, DocView, DocViewEvent}`, `pureoffice_core` and
//! `writer::dialogs`.

use super::dialogs::{DialogEvent, DialogResult};
use super::{images, layout, render, ImageOp, WriterView};
use crate::editor::core::{Core, EditKind, Pos, Selection};
use crate::model::{Align, Block, BlockKind, Document, Marks, RichText};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use crate::page::PageSetup;
use gpui::*;
use std::cell::Cell;
use std::path::PathBuf;

/// The metadata sidecar next to `assets/templates/{id}.xml`.
#[derive(serde::Deserialize, Default)]
struct TemplateMeta {
    #[serde(default)]
    page_setup: PageSetup,
}

fn page_setup_result_differs(current: &PageSetup, current_custom: Option<(f32, f32)>, next: &PageSetup, next_custom: Option<(f32, f32)>) -> bool {
    current != next || current_custom != next_custom
}

fn template_meta(id: &str) -> TemplateMeta {
    let want = format!("templates/{id}.json");
    crate::assets::FILES
        .iter()
        .find(|(name, _)| *name == want.as_str())
        .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default()
}

fn file_stem(path: &std::path::Path) -> String {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or("文档").to_string()
}


impl WriterView {
    /// The constructor for every `DocOpen` the shell can send.
    pub(crate) fn from_open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (doc, path, setup) = match open {
            DocOpen::Blank | DocOpen::New(_) => (Document::default(), None, PageSetup::default()),
            DocOpen::Template { id, xml, .. } => {
                let doc = xml
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .and_then(|s| crate::docxml::parse(s).ok())
                    .unwrap_or_default();
                // `<toc levels="…"/>` stays a `Raw` block for now; M2 turns it
                // into a live TOC block (see docs/m2a.md).
                (doc, None, template_meta(id).page_setup)
            }
            DocOpen::File(_) | DocOpen::DecryptedFile { .. } => {
                match Self::prepare_file_open(open) {
                    Ok(prepared)=>return Self::from_prepared_file(prepared,window,cx),
                    Err(e)=>{
                        let mut v=Self::build(Document::default(),None,PageSetup::default(),window,cx);
                        v.protection=crate::crypt::ProtectionState::opened(e.protected_origin);
                        v.toast(&e.message);
                        return v;
                    }
                }
            }
            DocOpen::Backup(meta, bytes) => {
                if meta.kind=="writer-recovery" {
                    return match pureoffice_core::recovery::read_writer(bytes) {
                        Ok(saved)=>{ let mut v=Self::build(saved.doc,None,saved.page,window,cx); v.source_package=saved.source; v.dirty_flag.set(true); v }
                        Err(e)=>{ let mut v=Self::build(Document::default(),None,PageSetup::default(),window,cx); v.toast(&e.to_string()); v }
                    };
                }
                let doc = std::str::from_utf8(bytes).ok().and_then(|s| crate::docxml::parse(s).ok()).unwrap_or_default();
                (doc, meta.path.clone(), PageSetup::default())
            }
            // 打印预览 opens a PdfView, never a WriterView.
            DocOpen::Preview { .. } => (Document::default(), None, PageSetup::default()),
        };
        let view = Self::build(doc, path, setup, window, cx);
        if matches!(open, DocOpen::Backup(..)) { view.dirty_flag.set(true); }
        view
    }

    /// Shared constructor: document + binding + page setup.
    pub(crate) fn build(doc: Document, path: Option<PathBuf>, setup: PageSetup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let dialogs = cx.new(|cx| super::dialogs::Dialogs::new(window, cx));
        // M2-comment: docs that already carry 批注 open with the rail on.
        let comments_visible = !doc.comments.is_empty();
        let mut view = WriterView {
            protection: crate::crypt::ProtectionState::default(),
            core: Core::new(doc),
            setup,
            pages: layout::Pages::default(),
            scroll: ScrollHandle::new(),
            focus,
            ribbon: crate::ribbon::RibbonState::default(),
            zoom: 0.,
            path,
            origin: None,
            source_package: None,
            notice: None,
            zoom_used: Cell::new(1.),
            line_hits: std::rc::Rc::new(std::cell::RefCell::new(vec![])),
            cell_hits: std::rc::Rc::new(std::cell::RefCell::new(vec![])),
            cell_snapshot: vec![],
            nav_open: true,
            format_marks: false,
            brush: None,
            brush_sticky: false,
            text_menu: None,
            img_menu: None,
            img_hits: std::rc::Rc::new(std::cell::RefCell::new(vec![])),
            img_snapshot: vec![],
            cell_palette: None,
            hover_cell: None,
            hover_table: None,
            hf_edit: None,
            table_menu: None,
            cell_drag: false,
            col_drag: None,
            unit_ix: Default::default(),
            dragging: false,
            pages_stale: true,
            embedded: true,
            toc: vec![],
            find: None,
            find_sub: None,
            find_matches: vec![],
            find_ix: 0,
            ime: None,
            goal_x: None,
            autoscroll_pending: false,
            dialogs,
            dirty_flag: Cell::new(false),
            save_pending: false,
            custom_paper_mm: None,
            dialog_sub: None,
            comments_visible,
            review_visible: false,
            eq_edit_pos: None,
            note_edit_pos: None,
            sect_edit: None,
            textbox_edit: None,
            eq_nos: Default::default(),
            note_nos: Default::default(),
        };
        let sub = cx.subscribe_in(&view.dialogs, window, |this, _, ev: &DialogEvent, window, cx| match ev {
            DialogEvent::Result(result) => this.apply_dialog_result(result, window, cx),
            DialogEvent::Cancelled => {
                this.eq_edit_pos = None;
                this.sect_edit = None;
                this.textbox_edit = None;
                this.note_edit_pos = None;
                this.focus.focus(window);
                cx.notify();
            }
        });
        view.dialog_sub = Some(sub);
        // A new document's title is a tab label here, not a first paragraph:
        // typing starts in the body (Word puts the caret on the first line).
        if let Some(first) = view.core.units().iter().find(|u| u.text && u.id != crate::editor::core::TITLE) {
            view.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(first.id, 0));
        }
        view.repaginate(window);
        view
    }

    // ------------------------------------------------------------- dialogs

    pub(crate) fn toast(&mut self, message: &str) {
        self.notice=Some(message.to_string().into());
    }

    pub fn open_page_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setup = self.setup.clone();
        let custom = self.custom_paper_mm;
        self.dialogs.update(cx, |d, cx| d.open_page_setup(&setup, custom, window, cx));
    }

    /// task-34: the same 页面设置 dialog, but for one 分节符 — the result is
    /// routed to `set_section_page` instead of the document setup.
    pub fn open_section_setup(&mut self, id: crate::model::BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let setup = self.core.section_setup(id).unwrap_or_else(|| self.setup.clone());
        self.sect_edit = Some(id);
        self.dialogs.update(cx, |d, cx| d.open_page_setup(&setup, self.custom_paper_mm, window, cx));
    }

    pub fn open_font_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.update(cx, |d, cx| d.open_font_dialog(Default::default(), window, cx));
    }

    pub fn open_para_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.update(cx, |d, cx| d.open_para_dialog(Default::default(), window, cx));
    }

    pub fn open_table_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.update(cx, |d, cx| d.open_table_dialog(window, cx));
    }

    pub fn open_equation_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.update(cx, |d, cx| d.open_equation_dialog("", window, cx));
    }

    pub fn open_link_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.core.selected_text();
        self.dialogs.update(cx, |d, cx| d.open_link_dialog(Some(&selected), window, cx));
    }

    pub fn open_header_footer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setup = self.setup.clone();
        self.dialogs.update(cx, |d, cx| d.open_header_footer(&setup, window, cx));
    }

    pub fn open_toc_level(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.update(cx, |d, cx| d.open_toc_level(3, window, cx));
    }

    pub fn open_word_count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let counts = super::dialogs::Dialogs::count(&self.core.doc.blocks, self.pages.len());
        self.dialogs.update(cx, |d, cx| d.open_word_count(counts, window, cx));
    }

    pub fn open_comment_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // M2-comment: cell selection gets its own message (feature-map §7.11).
        if self.core.selected_text().is_empty() {
            if self.core.is_in_table(self.core.sel.head.block) {
                self.toast("请在单元格内选择文字后添加批注");
            } else {
                self.toast("请先选择要批注的文字");
            }
            return;
        }
        self.dialogs.update(cx, |d, cx| d.open_comment_dialog(window, cx));
    }

    pub fn open_caption_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_image().is_none() {
            self.toast("请先选中一张图片");
            return;
        }
        self.dialogs.update(cx, |d, cx| d.open_caption_dialog(window, cx));
    }

    /// 插入 → 图片 (task-20): NSOpenPanel (the harness answers `pick`
    /// first), then `insert_image_path` copies the file into the library's
    /// `assets/` and inserts the block.
    pub fn pick_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        if let Some(p) = crate::devtools::take_pick().and_then(|paths| paths.into_iter().next()) {
            self.insert_image_path(&p, cx);
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::settings::text("插入图片").into()),
            extensions: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |e, _window, cx| e.insert_image_path(&p, cx));
            }
        })
        .detach();
    }

    /// Read one picked file, store it under `assets/` (format/size/dimension
    /// checks upstream's), insert the block. Failures toast, like uploads.
    fn insert_image_path(&mut self, p: &std::path::Path, cx: &mut Context<Self>) {
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("png").to_string();
        match std::fs::read(p).ok().and_then(|b| crate::editor::image::image_block_from(&b, &ext).ok()) {
            Some(b) => self.insert_image_block(b, cx),
            None => self.toast(crate::settings::text("识别图片宽高失败")),
        }
    }

    /// An image block goes after the caret (or over an empty paragraph);
    /// typing continues on a fresh paragraph under it.
    fn insert_image_block(&mut self, b: Block, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        self.core.checkpoint(EditKind::Other);
        let nid = self.core.insert_block(b);
        let p = self.core.ensure_paragraph_after(nid);
        self.core.sel = Selection::caret(Pos::new(p, 0));
        self.core.dirty = false;
        self.changed(cx);
    }

    /// 图片 menu/bar op (task-23, 7.12) on the block-selected image; the
    /// non-window variant used by the context menu.
    pub fn image_op(&mut self, op: ImageOp, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        self.img_menu = None;
        let Some(id) = self.selected_image() else { return };
        self.core.checkpoint(EditKind::Other);
        match op {
            ImageOp::Delete => {
                self.core.block_sel = None;
                self.core.delete_block(id);
                self.changed(cx);
                return;
            }
            ImageOp::Caption => return,
            _ => {}
        }
        if let ImageOp::Wrap(wrap) = op {
            self.core.set_image_wrap(id, wrap);
            self.core.dirty = false;
            self.changed(cx);
            return;
        }
        let nat = self.core.block(id).map(images::natural_wh).unwrap_or_default();
        if let Some(b) = self.core.block_mut(id)
            && let BlockKind::Image { width, height, .. } = &mut b.kind
        {
            match op {
                ImageOp::ZoomIn | ImageOp::ZoomOut => {
                    let f = if op == ImageOp::ZoomIn { 1.25 } else { 0.8 };
                    let (nw, nh) = match (*width, *height) {
                        (Some(w), Some(h)) => (w, h),
                        _ => nat,
                    };
                    *width = Some((nw * f).max(images::MIN));
                    *height = Some((nh * f).max(images::MIN));
                }
                ImageOp::Reset => {
                    *width = None;
                    *height = None;
                }
                _ => {}
            }
        }
        self.changed(cx);
    }

    /// Menu/bar op variant that needs the window (描述 → 题注对话框, 对齐).
    pub fn image_op_win(&mut self, op: ImageOp, window: &mut Window, cx: &mut Context<Self>) {
        if op != ImageOp::Caption && self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        match op {
            ImageOp::Caption => self.dialogs.update(cx, |d, cx| d.open_caption_dialog(window, cx)),
            ImageOp::Center | ImageOp::Right | ImageOp::Left => {
                let Some(id) = self.selected_image() else { return };
                self.core.checkpoint(EditKind::Other);
                if let Some(b) = self.core.block_mut(id) {
                    b.align = match op {
                        ImageOp::Center => Align::Center,
                        ImageOp::Right => Align::Right,
                        _ => Align::Left,
                    };
                }
                self.changed(cx);
            }
            _ => self.image_op(op, cx),
        }
    }

    pub fn apply_dialog_result(&mut self, result: &DialogResult, window: &mut Window, cx: &mut Context<Self>) {
        let boundary = match result {
            DialogResult::TrackingAuthor(_) | DialogResult::FromTemplate { .. } => None,
            DialogResult::PageSetup { .. } | DialogResult::HeaderFooter(_) | DialogResult::InsertTable { .. } | DialogResult::InsertToc { .. } => Some(crate::editor::core::TrackEditError::Structure),
            DialogResult::FontStyle(_) | DialogResult::Paragraph(_) | DialogResult::InsertLink { .. } => Some(crate::editor::core::TrackEditError::Formatting),
            _ => Some(crate::editor::core::TrackEditError::Object),
        };
        if let Some(error) = boundary && self.reject_tracked_operation(error, cx) {
            return;
        }
        match result {
            DialogResult::PageSetup { setup, custom_paper_mm } => {
                if let Some(id) = self.sect_edit.take() {
                    // Section-properties dialog: write to the section only.
                    self.core.set_section_page(id, setup.clone());
                    self.custom_paper_mm = *custom_paper_mm;
                    self.changed(cx);
                } else if page_setup_result_differs(&self.setup, self.custom_paper_mm, setup, *custom_paper_mm) {
                    self.setup = setup.clone();
                    self.custom_paper_mm = *custom_paper_mm;
                    self.changed(cx);
                }
            }
            DialogResult::HeaderFooter(hf) => {
                self.setup = hf.setup.clone();
                self.changed(cx);
            }
            DialogResult::InsertTable { rows, cols } => self.insert_table(*rows, *cols, cx),
            DialogResult::InsertEquation { latex, .. } => {
                // M4-equation: a dialog opened by double-clicking an equation
                // edits it in place (`EditKind::Equation` coalesces keystrokes).
                self.core.checkpoint(EditKind::Other);
                if let Some(pos) = self.eq_edit_pos.take() {
                    self.core.set_equation_source(pos, latex);
                } else {
                    self.core.insert_equation(latex);
                }
                self.core.dirty = false;
                self.changed(cx);
            }
            DialogResult::InsertLink { url, text } => {
                // M2a inserts the display text carrying the link mark (a
                // selection is replaced by it). Wrapping an existing selection
                // needs a marks-range API the core does not expose yet.
                self.core.checkpoint(EditKind::Typing);
                let mut marks = Marks::default();
                marks.link = Some(url.clone());
                self.core.pending_marks = Some(marks);
                self.core.insert_text(text);
                self.core.dirty = false;
                self.changed(cx);
            }
            DialogResult::InsertToc { levels } => {
                // A `Raw` block keeps the request in the file; M2 turns it into
                // a real TOC block with page numbers.
                let xml = format!("<toc levels=\"1-{levels}\"/>");
                self.core.checkpoint(EditKind::Other);
                self.core.insert_blocks(vec![Block::new(BlockKind::Raw { tag: "toc".into(), xml }, RichText::default())]);
                self.core.dirty = false;
                self.changed(cx);
            }
            DialogResult::FontStyle(fs) => {
                self.apply_font_style(fs);
                self.changed(cx);
            }
            DialogResult::Paragraph(para) => {
                self.apply_paragraph(para, cx);
                self.changed(cx);
            }
            // task-12 (writer-dialogs): 批注 note → 批注 list + anchor mark +
            // rail; 题注 → `图 {n} {text}` on the selected image.
            DialogResult::InsertComment { text, date } => self.add_comment(text, date, cx),
            DialogResult::EditComment { id, text } => {
                // task-30: a double-clicked note marker reuses this dialog —
                // `note_edit_pos` (not the comment id) decides the target.
                // task-35: a dblclicked text box edits via `textbox_edit`.
                if let Some(tb) = self.textbox_edit.take() {
                    self.core.set_textbox_body(tb, text);
                    self.changed(cx);
                } else if let Some(p) = self.note_edit_pos.take() {
                    self.core.set_note_body(p, text);
                    self.changed(cx);
                } else {
                    self.edit_comment(id, text, cx);
                }
            }
            DialogResult::InsertCaption { text } => self.insert_caption(text, cx),
            DialogResult::TrackingAuthor(author) => {
                let enabled = self.core.doc.tracking.enabled;
                if self.core.set_tracking(enabled, author) {
                    self.core.dirty = false;
                    self.changed(cx);
                }
            }
            DialogResult::FromTemplate { .. } => {
                self.toast("从模板新建由首页处理");
            }
        }
        self.focus.focus(window);
        cx.notify();
    }

    // --------------------------------------------------------------- saving

    fn macro_document(&self) -> bool {
        self.source_package.as_ref().is_some_and(|p|crate::docx::has_macros(p) || p.main_part().and_then(|m|p.content_types.of(&m)).is_some_and(|ct|ct.contains("macroEnabled")))
    }

    pub(crate) fn save_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        crate::compatibility::request(self,path,window,cx);
    }

    fn save_approved(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("docx").to_ascii_lowercase();
        let root = media_root();
        if self.macro_document() && !matches!(ext.as_str(),"docm"|"dotm") {
            self.toast(crate::settings::tr("此文档含宏，请另存为 .docm；原文件和修改均保留", "This document contains VBA; save as .docm. Original and edits retained")); cx.notify(); return;
        }
        let mut warnings=vec![];
        let bytes:Result<Vec<u8>,String> = match ext.as_str() {
            "rtf" => Ok(pureoffice_core::rtf::export(&self.core.doc).into_bytes()),
            "doc" => Ok(pureoffice_core::doc_write::export_with(&self.core.doc, Some(&root))),
            "xml" | "docxxml" => Ok(crate::docxml::serialize(&self.core.doc).into_bytes()),
            "md" | "markdown" => {
                let out = crate::markdown::export(&self.core.doc, &crate::markdown::Options::default());
                Ok(out.text.into_bytes())
            }
            "txt" => {
                let text: Vec<String> = self.core.doc.blocks.iter().map(|b| b.text.plain_text()).collect();
                Ok(text.join("\n").into_bytes())
            }
            _ => {
                crate::docx::export_preserving(
                    &self.core.doc,
                    &crate::docx::Options { library_root: Some(&root), sub_pages: &[], page: Some(&self.setup), toc: true },
                    self.source_package.as_ref(),pureoffice_opc::FileKind::from_ext(&ext),
                ).and_then(|out| {
                    if out.missing>0 { return Err(format!("{} media items could not be embedded; original retained",out.missing)); }
                    warnings=out.warnings; Ok(out.bytes)
                })
            }
        };
        // An open password applies to the docx family only.
        let kind=pureoffice_opc::FileKind::from_ext(&ext);
        let password=self.protection.output_password(kind);
        let written=bytes.map(|b|crate::crypt::seal(b,password)).and_then(|bytes| {
            self.protection.authorize_save(&path,kind)?;
            pureoffice_core::store::write_atomic(&path,&bytes).map_err(|e|e.to_string())
        });
        if let Err(e)=written { self.toast(&e); }
        else {
            if let Err(e)=self.protection.saved(&path,kind) { self.toast(&e); cx.notify(); return; }
            self.path = Some(path);
            self.origin = None;
            self.dirty_flag.set(false);
            if !warnings.is_empty() { self.toast(&warnings.join("; ")); }
            cx.emit(DocViewEvent::Saved);
        }
        cx.notify();
    }

    /// 字体与字形效果 → marks (M3: every field lands now).
    fn apply_font_style(&mut self, fs: &crate::writer::dialogs::FontStyleResult) {
        apply_font_style_to_core(&mut self.core,fs);
    }

}

pub(super) fn apply_font_style_to_core(core:&mut Core,fs:&crate::writer::dialogs::FontStyleResult) {
        if core.doc.tracking.enabled {
            core.reject_track_edit(crate::editor::core::TrackEditError::Formatting);
            return;
        }
        core.checkpoint(EditKind::Typing);
        for (on, set) in [(fs.bold, 0usize), (fs.italic, 1), (fs.underline, 2), (fs.strike, 3)] {
            if let Some(on) = on {
                core.apply_marks(move |m| match set {
                    0 => m.bold = on,
                    1 => m.italic = on,
                    2 => m.underline = on,
                    _ => m.strike = on,
                });
            }
        }
        if let Some(size) = fs.size_pt {
            let size = size.clamp(1., 400.);
            core.apply_marks(move |m| m.size = Some(size));
        }
        if let Some(name) = &fs.font {
            core.apply_marks(move |m| m.font = Some(name.to_string()));
        }
        if let Some(hex) = fs.color.as_ref().and_then(|c| crate::docxml::parse_hex_public(c)) {
            core.apply_marks(move |m| m.color_hex = Some(hex));
        }
        match (fs.superscript, fs.subscript) {
            (Some(true), _) => core.apply_marks(|m| m.vert = Some(crate::model::Vert::Superscript)),
            (_, Some(true)) => core.apply_marks(|m| m.vert = Some(crate::model::Vert::Subscript)),
            (Some(false), Some(false)) => core.apply_marks(|m| m.vert = None),
            _ => {}
        }
        core.dirty = false;
}

impl WriterView {

    /// 段落 → alignment + 段落属性 (M3).
    fn apply_paragraph(&mut self, para: &crate::writer::dialogs::ParaResult, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Formatting, cx) { return; }
        if self.core.sel.is_collapsed() {
            return;
        }
        let ids = self.core.selected_blocks();
        self.core.checkpoint(EditKind::Other);
        if let Some(kind) = para.align {
            let align = match kind {
                "center" => crate::model::Align::Center,
                "right" => crate::model::Align::Right,
                "justify" => crate::model::Align::Justify,
                _ => crate::model::Align::Left,
            };
            self.core.set_align(&ids, align);
        }
        for id in ids {
            let Some(block) = self.core.block_mut(id) else { continue };
            let p = &mut block.para;
            // The dialog speaks 字符 for indents and 磅 for spacing.
            let ch = 14.;
            if let Some(v) = para.indent_left_chars {
                p.indent_left = v * ch;
            }
            if let Some(v) = para.indent_right_chars {
                p.indent_right = v * ch;
            }
            if let Some(v) = para.first_line_chars {
                p.indent_first = v * ch;
            }
            if let Some(v) = para.space_before_pt {
                p.space_before = crate::page::pt_to_px(v);
            }
            if let Some(v) = para.space_after_pt {
                p.space_after = crate::page::pt_to_px(v);
            }
            if let Some(v) = para.line_spacing {
                p.line_spacing = v.max(0.);
            }
        }
        self.core.dirty = false;
    }

    pub(crate) fn document_title(&self) -> String {
        let t = self.core.doc.title.text.trim();
        if !t.is_empty() {
            return t.to_string();
        }
        if let Some(p) = self.path.as_ref().or(self.origin.as_ref()) {
            return file_stem(p);
        }
        "文字文稿1".to_string()
    }
}

/// Where imported documents' embedded images are written (`assets/…`
/// under it): the app's data folder, never the user's document folders.
pub(crate) fn media_root() -> PathBuf {
    crate::office::app_dir()
}

/// Load a file the shell was asked to open, by its content: .docx family
/// through the OOXML reader, .doc/.wps, .rtf and .odt through their readers,
/// DocxXML/Markdown/HTML/text as themselves. The flag is false for formats
/// saved as .docx instead of themselves (Word 97, WPS, ODT, templates,
/// macro templates).
/// (document, page setup, saves as itself, source package, was decrypted).
type OpenedWriter=(Document,PageSetup,bool,Option<pureoffice_opc::Package>);

pub(crate) struct PreparedWriterFile {
    path: PathBuf,
    opened: crate::crypt::OpenedBytes,
    imported: OpenedWriter,
}

pub(crate) struct WriterOpenError {
    pub message: String,
    protected_origin: Option<crate::crypt::FileIdentity>,
}

impl WriterView {
    pub(crate) fn prepare_file_open(open:&DocOpen)->Result<PreparedWriterFile,WriterOpenError> {
        let (path,opened)=crate::office::read_docopen_file(open).map_err(|e|WriterOpenError {message:e.to_string(),protected_origin:None})?;
        let imported=open_path(&path,&opened).map_err(|message|WriterOpenError {message,protected_origin:opened.protected_origin.clone()})?;
        Ok(PreparedWriterFile {path,opened,imported})
    }

    pub(crate) fn from_prepared_file(prepared:PreparedWriterFile,window:&mut Window,cx:&mut Context<Self>)->Self {
        let PreparedWriterFile {path,opened,imported:(doc,setup,keep,source)}=prepared;
        let mut v=Self::build(doc,keep.then(||path.clone()),setup,window,cx);
        v.source_package=source;
        v.protection=crate::crypt::ProtectionState::opened(opened.protected_origin.clone());
        if !keep { v.origin=Some(path);v.dirty_flag.set(true); }
        if opened.protected_origin.is_some() { v.toast(crate::crypt::opened_note()); }
        else if v.macro_document() { v.toast(crate::settings::tr("宏已保留，但不会运行；保存使用 .docm", "VBA is preserved, never executed; save as .docm")); }
        else if !keep { v.toast(crate::settings::tr("已打开副本；保存不会覆盖源模板或兼容格式", "Opened a copy; saving will not overwrite the source template or compatibility file")); }
        v
    }
}

fn open_path(path: &std::path::Path, opened: &crate::crypt::OpenedBytes) -> Result<OpenedWriter,String> {
    use pureoffice_opc::FileKind as K;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let bytes=opened.bytes.as_slice();
    let kind = opened.kind.unwrap_or_else(|| pureoffice_opc::sniff(bytes, &ext));
    let text = || String::from_utf8_lossy(bytes).trim_start_matches('\u{feff}').to_string();
    let doc = |d: Document| (d, PageSetup::default());
    let mut source=None;
    let (r, keep) = match kind {
        K::Docx | K::Docm | K::Dotx | K::Dotm => {
            let root = media_root();
            let library_root=opened.protected_origin.is_none().then_some(root.as_path());
            let imported=crate::docx::import(bytes,&crate::docx::ImportOptions { library_root }).map_err(|e|e.to_string())?;
            source=Some(pureoffice_opc::Package::read(bytes).map_err(|e|e.to_string())?);
            ((imported.doc,imported.page),matches!(kind,K::Docx|K::Docm))
        }
        K::Doc | K::Wps => {
            let root = media_root();
            (doc(pureoffice_core::doc::import_opts(bytes, &pureoffice_core::doc::ImportOptions { library_root: Some(&root) }).map_err(|_| "Cannot parse legacy Word file; source retained")?), kind == K::Doc)
        }
        K::Rtf => (doc(pureoffice_core::rtf::import(bytes)), true),
        K::Odt => (doc(pureoffice_core::odt::import(bytes).ok_or("Cannot parse ODT; source retained")?), false),
        K::Html => (doc(Document { blocks: crate::paste::html_to_blocks(&text()), ..Default::default() }), false),
        K::Markdown => (doc(Document { blocks: crate::markdown::from_markdown(&text()), ..Default::default() }), true),
        K::Txt if ext == "txt" || ext.is_empty() => {
            let t = text();
            let mut blocks: Vec<Block> = t.lines().filter(|l| !l.trim().is_empty()).map(Block::text).collect();
            if blocks.is_empty() {
                blocks.push(Block::text(""));
            }
            (doc(Document { blocks, ..Default::default() }), true)
        }
        K::EncryptedOoxml=>return Err(crate::settings::tr("此文件已加密，需要密码解密后打开；未修改源文件", "This file is encrypted and must be decrypted with its password before opening; source untouched").into()),
        _ if matches!(ext.as_str(),"xml"|"docxxml") => (doc(crate::docxml::parse(&text()).map_err(|e|e.to_string())?), true),
        _=>return Err(crate::settings::tr("不支持此文件格式；未修改源文件", "Unsupported file format; source untouched").into()),
    };
    Ok((r.0,r.1,keep,source))
}

impl crate::compatibility::CompatibleSave for WriterView {
    fn save_report(&self, path: &std::path::Path) -> pureoffice_opc::compatibility::Report {
        let ext=path.extension().and_then(|e|e.to_str()).unwrap_or("").to_ascii_lowercase();
        let mut report=pureoffice_core::compatibility::report(&self.core.doc,pureoffice_opc::FileKind::from_ext(&ext));
        if self.macro_document()&&!matches!(ext.as_str(),"docm"|"dotm") {
            report.add("writer.macros","含宏文档必须保存为 .docm 或 .dotm；不允许去掉宏","Macro-enabled documents must be saved as .docm or .dotm; removing macros is blocked",true);
        }
        report
    }

    fn save_pending(&self) -> bool {self.save_pending}
    fn set_save_pending(&mut self,pending:bool) {self.save_pending=pending;}
    fn write_approved(&mut self,path:PathBuf,cx:&mut Context<Self>) {self.save_approved(path,cx);}
}

impl Focusable for WriterView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<DocViewEvent> for WriterView {}

impl DocView for WriterView {
    const FAMILY: pureoffice_opc::Family = pureoffice_opc::Family::Writer;
    fn modal_open(&self, cx: &App) -> bool { self.save_pending||self.dialogs.read(cx).active.is_some() }
    fn can_encrypt(&self, _cx: &App) -> bool {
        // New documents save as .docx; files keep their own extension.
        self.path.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()).is_none_or(|e| matches!(e.to_ascii_lowercase().as_str(), "docx" | "docm" | "dotx" | "dotm"))
    }
    fn encrypted(&self, _cx: &App) -> bool { self.protection.encrypted() }
    fn recovery_sensitive(&self, _cx: &App) -> bool { self.protection.sensitive() }
    fn set_password(&mut self, password: Option<String>, cx: &mut Context<Self>) {
        if self.protection.password() != password.as_deref() {
            self.protection.set_password(password);
            self.dirty_flag.set(true);
            cx.emit(DocViewEvent::Changed);
            cx.notify();
        }
    }
    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::from_open(open, window, cx)
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.document_title().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        self.dirty_flag.get()
    }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_pending {return;}
        let protected_target=self.path.as_ref().is_some_and(|p|self.protection.is_protected_path(p)&&self.protection.output_password(pureoffice_opc::FileKind::from_ext(p.extension().and_then(|e|e.to_str()).unwrap_or(""))).is_none());
        if !as_copy && !protected_target && let Some(path) = self.path.clone() {
            return self.save_to(path, window, cx);
        }
        let ext=if self.macro_document() { "docm" } else { "docx" };
        let name = format!("{}.{ext}", self.document_title().replace(['/', ':', '\\'], "_"));
        // `transfer::save_path` is the app's single save channel: devtools `pick`
        // answers it first, the system panel otherwise.
        let rx = crate::transfer::save_path(&name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let path = rx.await;
            this.update_in(cx, |view, window, cx| {
                if let Some(path)=path {view.save_to(path, window, cx);}
                crate::office::restore_editor_focus(window,cx.entity_id(),cx);
            }).ok();
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, _window: &mut Window, cx: &mut Context<Self>) {
        match command {
            DocCommand::ZoomIn => self.step_zoom(0.1, cx),
            DocCommand::ZoomOut => self.step_zoom(-0.1, cx),
            DocCommand::ZoomReset => self.set_zoom(1.0, cx),
            DocCommand::ZoomPageWidth => self.set_zoom(0., cx),
            DocCommand::InsertPageBreak => {
                if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
                self.core.checkpoint(EditKind::Other);
                self.core.insert_blocks(vec![Block::new(BlockKind::PageBreak, RichText::default())]);
                self.core.dirty = false;
                self.changed(cx);
            }
            DocCommand::Find | DocCommand::Replace => self.open_find(_window, cx),
            // The remaining commands open from the Ribbon (M2).
            DocCommand::ExportPdf => super::pdf::export_pdf(self, _window, cx),
            DocCommand::Print => super::pdf::print_doc(self, _window, cx),
            DocCommand::Undo | DocCommand::Redo | DocCommand::DocInfo | DocCommand::ClearFormat | DocCommand::InsertComment | DocCommand::ToggleNav => {}
        }
    }

    /// 打印预览: the same paint ops as ExportPdf, as bytes.
    fn pdf_bytes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Vec<u8>> {
        if let Err(e)=super::pdf::validate_word_art(&self.core.doc) {self.toast(&e); cx.notify(); return None;}
        if self.pages_stale || self.pages.pages.is_empty() {
            self.repaginate(window);
        }
        pureoffice_core::pdf::render(&super::pdf::to_pdf_doc(self)).ok()
    }

    fn ribbon(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(super::ribbon::render_ribbon(self, _window, cx))
    }

    fn backup_snapshot(&self, _cx: &App) -> Option<Vec<u8>> {
        if self.protection.sensitive() { return None; }
        pureoffice_core::recovery::writer_snapshot(&self.core.doc,&self.setup,self.source_package.as_ref())
    }

    fn backup_ext(&self) -> &'static str { "writer-recovery" }

    fn page_info(&self, _cx: &App) -> (usize, usize) {
        (self.current_page().max(1), self.pages.len().max(1))
    }

    fn word_count(&self, _cx: &App) -> usize {
        self.document_word_count()
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        if self.path.is_none()
            && let Some(o) = &self.origin
        {
            return match o.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
                Some("doc") => "DOC · 兼容模式",
                Some("wps") => "WPS · 兼容模式",
                Some("odt") => "ODT · 兼容模式",
                Some("dotx") | Some("dotm") => "模板",
                Some("docm") => "DOCM · 宏已保留（不运行）",
                _ => "兼容模式",
            };
        }
        match self.path.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
            Some("docx") => "DOCX",
            Some("docm") => "DOCM · 宏已保留（不运行）",
            Some("xml") => "DocxXML",
            Some("md") | Some("markdown") => "Markdown",
            Some("txt") => "纯文本",
            Some("rtf") => "RTF",
            Some("doc") => "DOC",
            _ => "DocxXML",
        }
    }

    fn commands(&self) -> Vec<crate::ribbon::CmdInfo> {
        super::ribbon::ribbon().infos()
    }

    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        super::ribbon::ribbon().run(id, self, window, cx)
    }

    fn zoom_pct(&self, _cx: &App) -> u32 {
        ((self.zoom_used() / render::BASE_SCALE) * 100.).round() as u32
    }
}


/// Ribbon entry points for the trait-owned commands (they are private to this
/// module, the Ribbon lives in a sibling one).
impl WriterView {
    pub fn send_command(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        self.command(command, window, cx)
    }
}
