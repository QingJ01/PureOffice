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

fn docx_save_toc(doc: &Document, source: Option<&pureoffice_opc::Package>) -> Result<bool, String> {
    let source_toc = match source {
        Some(package) => crate::docx::source_has_toc(package).map_err(|error| error.to_string())?,
        None => true,
    };
    let mut raw_toc = false;
    doc.for_each_block(|block| {
        if matches!(&block.kind, BlockKind::Raw { tag, .. } if tag == "toc") { raw_toc = true; }
    });
    Ok(source_toc || raw_toc)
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
            DocOpen::File(_) | DocOpen::PreparedZip { .. } | DocOpen::DecryptedFile { .. } => {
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
            core: Core::with_page_state(doc, setup),
            pages: layout::Pages::default(),
            scroll: ScrollHandle::new(),
            focus,
            ribbon: crate::ribbon::RibbonState::default(),
            zoom: 0.,
            library_id: None,
            path,
            origin: None,
            source_package: None,
            notice: None,
            save_notice: false,
            zoom_used: Cell::new(1.),
            line_hits: std::rc::Rc::new(std::cell::RefCell::new(vec![])),
            cell_hits: std::rc::Rc::new(std::cell::RefCell::new(vec![])),
            cell_snapshot: vec![],
            nav_open: true,
            styles_open: false,
            ruler_open: false,
            outline: Default::default(),
            merge: None,
            ruler_drag: None,
            ruler_tab: crate::model::TabAlign::Left,
            ruler_bounds: Default::default(),
            format_marks: false,
            brush: None,
            brush_sticky: false,
            fmt: Default::default(),
            text_menu: None,
            spell_menu: None,
            spell_dialog: None,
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
            index: vec![],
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
            save_fingerprint: None,
            dialog_sub: None,
            comments_visible,
            review_visible: false,
            review_cursor: None,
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
        self.save_notice=false;
    }

    fn save_toast(&mut self, message: &str) {
        self.toast(message);
        self.save_notice=true;
    }

    pub(super) fn persist_library_page(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.library_id.clone() else { return };
        let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
            self.toast("Could not save page setup: document library is unavailable");
            cx.notify();
            return;
        };
        if let Err(error) = store.set_page(&id, self.page_setup().clone()) {
            self.toast(&format!("Could not save page setup: {error}"));
            cx.notify();
        }
    }

    pub(super) fn persist_library_document(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.library_id.clone() else { return };
        let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
            self.toast("Could not save document: document library is unavailable");
            cx.notify();
            return;
        };
        if let Err(error) = store.save(&id, &self.core.doc) {
            self.toast(&format!("Could not save document: {error}"));
            cx.notify();
        }
    }

    pub fn open_page_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setup = self.page_setup().clone();
        let custom = self.core.page_state().custom_paper_mm();
        self.dialogs.update(cx, |d, cx| d.open_page_setup(&setup, custom, window, cx));
    }

    /// task-34: the same 页面设置 dialog, but for one 分节符 — the result is
    /// routed to `set_section_page` instead of the document setup.
    pub fn open_section_setup(&mut self, id: crate::model::BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.core.section_setup(id) else { self.sect_edit = None; return };
        self.sect_edit = Some(id);
        self.dialogs.update(cx, |d, cx| d.open_page_setup(&setup, None, window, cx));
    }

    pub fn open_font_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Seeded from the caret's run; OK applies only what the user changed.
        let m = self.caret_marks();
        let vert = |v| Some(m.vert == Some(v));
        let current = super::dialogs::FontStyleResult { font: m.font.clone(), size_pt: self.size_value().parse().ok(), color: None, bold: Some(m.bold), italic: Some(m.italic), underline: Some(m.underline), strike: Some(m.strike), superscript: vert(crate::model::Vert::Superscript), subscript: vert(crate::model::Vert::Subscript) };
        self.dialogs.update(cx, |d, cx| d.open_font_dialog(current, window, cx));
    }

    pub fn open_para_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.paragraph_values();
        self.dialogs.update(cx, |d, cx| d.open_para_dialog(current, window, cx));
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
        let setup = self.page_setup().clone();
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
            DialogResult::TrackingAuthor(_) | DialogResult::FromTemplate { .. } | DialogResult::InsertSymbol(_) | DialogResult::Form(_) => None,
            DialogResult::PageSetup { .. } if self.sect_edit.is_some() => None,
            DialogResult::PageSetup { .. } | DialogResult::HeaderFooter(_) | DialogResult::InsertTable { .. } | DialogResult::InsertToc { .. } => Some(crate::editor::core::TrackEditError::Structure),
            DialogResult::FontStyle(_) | DialogResult::Paragraph(_) => None,
            DialogResult::InsertLink { .. } => Some(crate::editor::core::TrackEditError::Formatting),
            _ => Some(crate::editor::core::TrackEditError::Object),
        };
        if let Some(error) = boundary && self.reject_tracked_operation(error, cx) {
            return;
        }
        match result {
            DialogResult::PageSetup { setup, .. } => {
                if let Some(id) = self.sect_edit.take() {
                    if self.core.set_section_page(id, setup.clone()) { self.changed(cx); self.persist_library_document(cx); }
                    else { self.show_track_error(cx); }
                } else {
                    let changed = self.core.set_page_state(setup.clone());
                    if changed { self.changed(cx); self.persist_library_page(cx); }
                    else { self.show_track_error(cx); }
                }
            }
            DialogResult::HeaderFooter(hf) => {
                if self.core.set_page_state(hf.setup.clone()) { self.changed(cx); self.persist_library_page(cx); }
                else { self.show_track_error(cx); }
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
            DialogResult::InsertSymbol(text) => self.insert_text(text, cx),
            DialogResult::Form(values) => self.apply_form(values, window, cx),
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

    fn save_approved(&mut self, path: PathBuf, target: crate::save_conflict::SaveTarget, cx: &mut Context<Self>) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("docx").to_ascii_lowercase();
        let root = media_root();
        if self.macro_document() && !matches!(ext.as_str(),"docm"|"dotm") {
            self.save_toast(crate::settings::tr("此文档含宏，请另存为 .docm；原文件和修改均保留", "This document contains VBA; save as .docm. Original and edits retained")); cx.notify(); return;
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
                docx_save_toc(&self.core.doc, self.source_package.as_ref()).and_then(|toc| {
                    crate::docx::export_preserving(
                        &self.core.doc,
                        &crate::docx::Options { library_root: Some(&root), sub_pages: &[], page: Some(self.page_setup()), toc },
                        self.source_package.as_ref(),pureoffice_opc::FileKind::from_ext(&ext),
                    ).and_then(|out| {
                        if out.missing>0 { return Err(format!("{} media items could not be embedded; original retained",out.missing)); }
                        warnings=out.warnings; Ok(out.bytes)
                    })
                })
            }
        };
        // An open password applies to the docx family only.
        let kind=pureoffice_opc::FileKind::from_ext(&ext);
        let password=self.protection.output_password(kind);
        let written=bytes.map(|b|crate::crypt::seal(b,password)).and_then(|bytes| {
            self.protection.authorize_save(&path,kind)?;
            target.write(&path,&bytes).map_err(|e|e.to_string())
        });
        match written {
            Ok(fingerprint) => {
                if let Err(e)=self.protection.saved(&path,kind) { self.save_toast(&e); cx.notify(); return; }
                self.save_fingerprint = fingerprint;
                self.path = Some(path);
                self.origin = None;
                self.dirty_flag.set(false);
                if !warnings.is_empty() { self.save_toast(&warnings.join("; ")); }
                else if self.save_notice { self.notice=None; self.save_notice=false; }
                cx.emit(DocViewEvent::Saved);
            }
            Err(e) => self.save_toast(&e),
        }
        cx.notify();
    }

    /// 字体与字形效果 → marks (M3: every field lands now).
    fn apply_font_style(&mut self, fs: &crate::writer::dialogs::FontStyleResult) {
        apply_font_style_to_core(&mut self.core,fs);
    }

}

pub(super) fn apply_font_style_to_core(core:&mut Core,fs:&crate::writer::dialogs::FontStyleResult) {
        let (bold, italic, underline, strike) = (fs.bold, fs.italic, fs.underline, fs.strike);
        let size = fs.size_pt.map(|size| size.clamp(1., 400.));
        let font = fs.font.clone();
        let color = fs.color.as_ref().and_then(|c| crate::docxml::parse_hex_public(c));
        let (superscript, subscript) = (fs.superscript, fs.subscript);
        core.apply_marks(move |m| {
            if let Some(on) = bold { m.bold = on; }
            if let Some(on) = italic { m.italic = on; }
            if let Some(on) = underline { m.underline = on; }
            if let Some(on) = strike { m.strike = on; }
            if let Some(size) = size { m.size = Some(size); }
            if let Some(name) = &font { m.font = Some(name.clone()); }
            if let Some(hex) = color { m.color_hex = Some(hex); }
            match (superscript, subscript) {
                (Some(true), _) => m.vert = Some(crate::model::Vert::Superscript),
                (_, Some(true)) => m.vert = Some(crate::model::Vert::Subscript),
                (Some(false), Some(false)) => m.vert = None,
                _ => {}
            }
        });
        core.dirty = false;
}

impl WriterView {

    /// 段落 → alignment + 段落属性 (M3).
    fn apply_paragraph(&mut self, para: &crate::writer::dialogs::ParaResult, _cx: &mut Context<Self>) {
        let ids = self.para_targets();
        let align = para.align.map(|kind| match kind {
            "center" => crate::model::Align::Center,
            "right" => crate::model::Align::Right,
            "justify" => crate::model::Align::Justify,
            _ => crate::model::Align::Left,
        });
        let indent_left = para.indent_left_chars;
        let indent_right = para.indent_right_chars;
        let first_line = para.first_line_chars;
        let space_before = para.space_before_pt;
        let space_after = para.space_after_pt;
        let line_spacing = para.line_spacing;
        let rule = para.line_rule.unwrap_or_default();
        self.core.update_paragraph_format(&ids, move |format| {
            if let Some(align) = align { format.align = align; }
            let p = &mut format.para;
            // The dialog speaks 字符 for indents and 磅 for spacing.
            let ch = 14.;
            if let Some(v) = indent_left {
                p.indent_left = v * ch;
            }
            if let Some(v) = indent_right {
                p.indent_right = v * ch;
            }
            if let Some(v) = first_line {
                p.indent_first = v * ch;
            }
            if let Some(v) = space_before {
                p.space_before = crate::page::pt_to_px(v);
            }
            if let Some(v) = space_after {
                p.space_after = crate::page::pt_to_px(v);
            }
            if let Some(v) = line_spacing {
                use crate::model::AbsoluteLineSpacing as A;
                use crate::writer::dialogs::LineRule;
                let twips = (v * 20.).round() as i32;
                match rule {
                    LineRule::Multiple => { p.line_spacing = v.max(0.); p.absolute_line_spacing = None; }
                    LineRule::AtLeast => { p.line_spacing = 0.; p.absolute_line_spacing = Some(A::AtLeast(twips)); }
                    LineRule::Exact => { p.line_spacing = 0.; p.absolute_line_spacing = Some(A::Exact(twips)); }
                }
            }
        });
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
/// (document, page setup, saves as itself, source package, import warnings).
pub(super) type OpenedWriter=(Document,PageSetup,bool,Option<pureoffice_opc::Package>,Vec<String>);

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
        let PreparedWriterFile {path,opened,imported:(doc,setup,keep,source,mut warnings)}=prepared;
        let mut v=Self::build(doc,keep.then(||path.clone()),setup,window,cx);
        v.save_fingerprint=opened.fingerprint;
        v.source_package=source;
        v.protection=crate::crypt::ProtectionState::opened(opened.protected_origin.clone());
        if !keep { v.origin=Some(path);v.dirty_flag.set(true); }
        if opened.protected_origin.is_some() { warnings.push(crate::crypt::opened_note().into()); }
        else if v.macro_document() { warnings.push(crate::settings::tr("宏已保留，但不会运行；保存使用 .docm", "VBA is preserved, never executed; save as .docm").into()); }
        else if !keep { warnings.push(crate::settings::tr("已打开副本；保存不会覆盖源模板或兼容格式", "Opened a copy; saving will not overwrite the source template or compatibility file").into()); }
        if let Some(message)=crate::transfer::import_warning_toast(&warnings) {v.toast(&message);}
        v
    }
}

pub(super) fn open_path(path: &std::path::Path, opened: &crate::crypt::OpenedBytes) -> Result<OpenedWriter,String> {
    use pureoffice_opc::FileKind as K;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let bytes=opened.bytes.as_slice();
    let kind = opened.kind.unwrap_or_else(|| pureoffice_opc::sniff(bytes, &ext));
    let text = || String::from_utf8_lossy(bytes).trim_start_matches('\u{feff}').to_string();
    let doc = |d: Document| (d, PageSetup::default());
    let mut source=None;
    let mut warnings=Vec::new();
    let (r, keep) = match kind {
        K::Docx | K::Docm | K::Dotx | K::Dotm => {
            let root = media_root();
            let library_root=opened.protected_origin.is_none().then_some(root.as_path());
            let imported=crate::docx::import(bytes,&crate::docx::ImportOptions { library_root }).map_err(|e|e.to_string())?;
            source=Some(pureoffice_opc::Package::read(bytes).map_err(|e|e.to_string())?);
            warnings=imported.warnings;
            ((imported.doc,imported.page),matches!(kind,K::Docx|K::Docm))
        }
        K::Doc | K::Wps => {
            let root = media_root();
            (doc(pureoffice_core::doc::import_opts(bytes, &pureoffice_core::doc::ImportOptions { library_root: Some(&root) }).map_err(|_| "Cannot parse legacy Word file; source retained")?), kind == K::Doc)
        }
        K::Rtf => (doc(pureoffice_core::rtf::import(bytes)), true),
        K::Odt => {
            let root = media_root();
            let library_root = opened.protected_origin.is_none().then_some(root.as_path());
            (doc(pureoffice_core::odt::import_opts(bytes, &pureoffice_core::odt::ImportOptions { library_root }).ok_or("Cannot parse ODT; source retained")?), false)
        }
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
    Ok((r.0,r.1,keep,source,warnings))
}

impl crate::compatibility::CompatibleSave for WriterView {
    fn save_report(&self, path: &std::path::Path) -> pureoffice_opc::compatibility::Report {
        let ext=path.extension().and_then(|e|e.to_str()).unwrap_or("").to_ascii_lowercase();
        let mut report=pureoffice_core::compatibility::report(&self.core.doc,pureoffice_opc::FileKind::from_ext(&ext));
        pureoffice_core::compatibility::page_report(&self.core.doc,self.page_setup(),pureoffice_opc::FileKind::from_ext(&ext),&mut report);
        if self.macro_document()&&!matches!(ext.as_str(),"docm"|"dotm") {
            report.add("writer.macros","含宏文档必须保存为 .docm 或 .dotm；不允许去掉宏","Macro-enabled documents must be saved as .docm or .dotm; removing macros is blocked",true);
        }
        report
    }

    fn save_pending(&self) -> bool {self.save_pending}
    fn set_save_pending(&mut self,pending:bool) {self.save_pending=pending;}
    fn save_fingerprint(&self) -> Option<crate::save_conflict::FileFingerprint> {self.save_fingerprint}
    fn write_approved(&mut self,path:PathBuf,target:crate::save_conflict::SaveTarget,cx:&mut Context<Self>) {self.save_approved(path,target,cx);}
}

impl Focusable for WriterView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<DocViewEvent> for WriterView {}

impl DocView for WriterView {
    const FAMILY: pureoffice_opc::Family = pureoffice_opc::Family::Writer;
    fn modal_open(&self, cx: &App) -> bool { self.save_pending||self.dialogs.read(cx).active.is_some()||self.spell_dialog.is_some() }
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
        let (doc,warnings)=match super::pdf::to_pdf_doc_with_warnings(self, window) {Ok(doc)=>doc,Err(e)=>{self.toast(&format!("PDF 预览失败 / Preview failed: {e}"));cx.notify();return None;}};
        if let Some(warning)=warnings.first() {self.toast(warning);cx.notify();}
        pureoffice_core::pdf::render(&doc).ok()
    }

    fn ribbon(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(super::ribbon::render_ribbon(self, _window, cx))
    }

    fn backup_snapshot(&self, _cx: &App) -> Option<Vec<u8>> {
        if self.protection.sensitive() { return None; }
        pureoffice_core::recovery::writer_snapshot(&self.core.doc,self.page_setup(),self.source_package.as_ref())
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

#[cfg(test)]
mod docx_save_toc_regression_tests {
    use super::docx_save_toc;
    use crate::docx::{ImportOptions, Options, export, export_preserving, import};
    use crate::editor::core::Core;
    use crate::model::{Block, BlockKind, Document, Marks, RichText, Table, TableCell, TrackKind, Tracked};
    use pureoffice_opc::{FileKind, Package};

    #[test]
    fn wordart_import_warnings_reach_writer_and_home_toast_payloads() {
        let doc=Document {blocks:vec![Block::new(BlockKind::TextBox(crate::model::TextBox {word_art:Some(crate::model::WordArt::default()),..Default::default()}),RichText::plain("WordArt"))],..Default::default()};
        let native=export(&doc,&Options::default()).bytes;
        let mut package=Package::read(&native).unwrap();let main=package.main_part().unwrap();
        let xml=package.text(&main).unwrap();assert!(xml.contains("<w14:textFill>"));
        package.put(&main,xml.replacen("<w14:textFill>","<w14:scene3d/><w14:textFill>",1).into_bytes(),None);
        let foreign=package.write();
        for (bytes,expected) in [(&native,false),(&foreign,true)] {
            for _ in 0..2 {
                let home=import(bytes,&ImportOptions::default()).unwrap();
                let home_toast=crate::transfer::import_warning_toast(&home.warnings);
                let opened=crate::crypt::OpenedBytes {bytes:std::sync::Arc::new(bytes.clone()),fingerprint:None,protected_origin:None,kind:Some(FileKind::Docx)};
                let writer=super::open_path(std::path::Path::new("wordart.docx"),&opened).unwrap();
                let writer_toast=crate::transfer::import_warning_toast(&writer.4);
                assert_eq!(writer_toast,home_toast);assert_eq!(writer_toast.is_some(),expected);
                if let Some(message)=writer_toast {assert_eq!(message.matches("Foreign WordArt effects or warps were preserved").count(),1);}
                assert!(writer.2);assert_eq!(writer.0.blocks[0].text.text,"WordArt");
                assert!(!crate::docxml::serialize(&writer.0).contains("Foreign WordArt effects or warps were preserved"));
            }
        }
        let broken=crate::crypt::OpenedBytes {bytes:std::sync::Arc::new(b"not a DOCX".to_vec()),fingerprint:None,protected_origin:None,kind:Some(FileKind::Docx)};
        assert!(super::open_path(std::path::Path::new("broken.docx"),&broken).is_err());
        assert!(import(&broken.bytes,&ImportOptions::default()).is_err());
    }

    fn heading_doc() -> Document {
        let mut blocks = Vec::new();
        for level in 1..=3 {
            let mut plain = RichText::default();
            plain.push(&format!("Plain H{level} "), Marks { bold: true, ..Default::default() });
            plain.push("split heading", Marks { italic: true, underline: true, ..Default::default() });
            blocks.push(Block::new(BlockKind::Heading { level, seq_auto: false }, plain));
            for (kind, label) in [(TrackKind::Ins, "inserted"), (TrackKind::Del, "deleted")] {
                let mut text = RichText::default();
                text.push(&format!("Tracked H{level} "), Marks { bold: true, ..Default::default() });
                text.push(label, Marks {
                    italic: true,
                    underline: true,
                    tracked: Some(Tracked {
                        kind,
                        id: format!("heading-{level}-{kind:?}"),
                        author: "Review Author".into(),
                        date: "2025-03-04T05:06:07Z".into(),
                    }),
                    ..Default::default()
                });
                text.push(" tail", Marks { strike: true, ..Default::default() });
                blocks.push(Block::new(BlockKind::Heading { level, seq_auto: false }, text));
            }
        }
        Document { blocks, ..Default::default() }
    }

    fn charwise_marks(text: &RichText) -> Vec<(char, Marks)> {
        text.spans().flat_map(|(range, marks)| text.text[range].chars().map(move |ch| (ch, marks.clone()))).collect()
    }

    fn reviewed_text(text: &RichText, accept: bool) -> String {
        let mut output = String::new();
        for (range, marks) in text.spans() {
            let keep = match marks.tracked.as_ref().map(|tracked| tracked.kind) {
                Some(TrackKind::Del) => !accept,
                Some(TrackKind::Ins) => accept,
                None => true,
            };
            if keep { output.push_str(&text.text[range]); }
        }
        output
    }

    fn assert_heading_projection(expected: &Document, actual: &Document, label: &str) {
        assert_eq!(actual.blocks.len(), expected.blocks.len(), "{label}");
        for (index, (expected, actual)) in expected.blocks.iter().zip(&actual.blocks).enumerate() {
            let BlockKind::Heading { level, seq_auto: false } = &expected.kind else { panic!("{label}: expected manual heading {index}") };
            assert_eq!(actual.kind, BlockKind::Heading { level: *level, seq_auto: false }, "{label} block {index}");
            assert_eq!(actual.text.text, expected.text.text, "{label} block {index}");
            assert_eq!(charwise_marks(&actual.text), charwise_marks(&expected.text), "{label} marks {index}");
        }
    }

    fn assert_toc_saved(bytes: &[u8], label: &str) {
        let package = Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let xml = package.text(&main).unwrap();
        assert!(xml.contains("docPartGallery"), "{label}: {xml}");
        assert!(xml.contains(" TOC "), "{label}: {xml}");
    }

    fn assert_preserving_toc_roundtrips(mut source: Package, label: &str) {
        assert!(crate::docx::source_has_toc(&source).unwrap(), "{label}: source TOC");
        let mut current = import(&source.write(), &ImportOptions::default()).unwrap().doc;
        assert!(!current.blocks.is_empty(), "{label}: imported headings");
        for pass in 0..2 {
            let toc = docx_save_toc(&current, Some(&source)).unwrap();
            assert!(toc, "{label} pass {pass}: helper decision");
            let saved = export_preserving(&current, &Options { toc, ..Default::default() }, Some(&source), FileKind::Docx).unwrap();
            assert_toc_saved(&saved.bytes, &format!("{label} pass {pass}"));
            source = Package::read(&saved.bytes).unwrap();
            current = import(&saved.bytes, &ImportOptions::default()).unwrap().doc;
        }
    }

    fn source_with_used_toc_style(doc: &Document) -> Package {
        let bytes = export(doc, &Options { toc: false, ..Default::default() }).bytes;
        let mut source = Package::read(&bytes).unwrap();
        let main = source.main_part().unwrap();
        let mut document = source.text(&main).unwrap();
        let toc_paragraph = r#"<w:p><w:pPr><w:pStyle w:val="CustomContents"/></w:pPr><w:r><w:t>Old TOC entry</w:t></w:r></w:p>"#;
        assert_eq!(document.matches("</w:body>").count(), 1);
        document = document.replace("</w:body>", &format!("{toc_paragraph}</w:body>"));
        source.put(&main, document.into_bytes(), None);

        let styles_part = source.rels(&main).into_iter().find(|rel| rel.short_kind() == "styles").map(|rel| rel.target).unwrap_or_else(|| "word/styles.xml".into());
        let mut styles = source.text(&styles_part).unwrap_or_else(|| format!(r#"<w:styles xmlns:w="{}"></w:styles>"#, "http://schemas.openxmlformats.org/wordprocessingml/2006/main"));
        let closing = styles.rfind("</w:styles>").unwrap();
        styles.insert_str(closing, r#"<w:style w:type="paragraph" w:styleId="CustomContents"><w:name w:val="Table of Contents 1"/></w:style>"#);
        source.put(&styles_part, styles.into_bytes(), None);
        Package::read(&source.write()).unwrap()
    }

    #[test]
    fn writer_no_toc_preserve() {
        let expected = heading_doc();
        let bytes = export(&expected, &Options { toc: false, ..Default::default() }).bytes;
        let mut source = Package::read(&bytes).unwrap();
        let mut current = import(&bytes, &ImportOptions::default()).unwrap().doc;
        assert_heading_projection(&expected, &current, "initial import");
        for pass in 0..2 {
            let toc = docx_save_toc(&current, Some(&source)).unwrap();
            assert!(!toc, "pass {pass}");
            let saved = export_preserving(&current, &Options { toc, ..Default::default() }, Some(&source), FileKind::Docx).unwrap();
            let saved_package = Package::read(&saved.bytes).unwrap();
            let main = saved_package.main_part().unwrap();
            let xml = saved_package.text(&main).unwrap();
            assert!(!xml.contains("docPartGallery"), "pass {pass}: {xml}");
            assert!(!xml.contains(" TOC "), "pass {pass}: {xml}");
            let next = import(&saved.bytes, &ImportOptions::default()).unwrap().doc;
            assert_heading_projection(&expected, &next, &format!("pass {pass}"));
            current = next;
            source = saved_package;
        }

        for accept in [true, false] {
            let mut core = Core::new(current.clone());
            assert!(core.review_all(accept) > 0, "accept={accept}");
            for (index, block) in core.doc.blocks.iter().enumerate() {
                assert_eq!(block.text.text, reviewed_text(&current.blocks[index].text, accept), "accept={accept} block {index}");
                assert!(block.text.runs.iter().all(|run| run.marks.tracked.is_none()), "accept={accept} block {index}");
            }
            assert_ne!(core.doc, current, "accept={accept}");
            assert!(core.undo(), "accept={accept}");
            assert_eq!(core.doc, current, "accept={accept}");
        }
    }

    #[test]
    fn writer_toc_decision_preserves_defaults_source_and_raw_intent() {
        let doc = heading_doc();
        assert!(docx_save_toc(&doc, None).unwrap());

        let empty_source = Package::read(&export(&Document::default(), &Options::default()).bytes).unwrap();
        assert!(!docx_save_toc(&doc, Some(&empty_source)).unwrap());

        let mut nested = Block::new(BlockKind::Quote, RichText::default());
        nested.children.push(Block::new(BlockKind::Raw { tag: "toc".into(), xml: String::new() }, RichText::default()));
        assert!(docx_save_toc(&Document { blocks: vec![nested], ..Default::default() }, Some(&empty_source)).unwrap());

        let cell = TableCell {
            blocks: vec![Block::new(BlockKind::Raw { tag: "toc".into(), xml: String::new() }, RichText::default())],
            bg: None,
            border: None,
            valign: None,
            colspan: 1,
            rowspan: 1,
            vertical: false,
        };
        let table = Block::new(BlockKind::Table(Table { column_grid: None, column_revisions: vec![None; 1],
            col_widths: vec![100.],
            col_aligns: vec![None],
            header_rows: 0,
            header_col: false,
            row_revisions: vec![None],
            rows: vec![vec![cell]],
        }), RichText::default());
        assert!(docx_save_toc(&Document { blocks: vec![table], ..Default::default() }, Some(&empty_source)).unwrap());

        let toc_xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt></w:body></w:document>"#;
        let mut source = Package::new();
        source.put("word/document.xml", toc_xml.as_bytes().to_vec(), None);
        let source = Package::read(&source.write()).unwrap();
        assert!(docx_save_toc(&Document::default(), Some(&source)).unwrap());

        let headings = Document { blocks: vec![Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("Heading"))], ..Default::default() };
        let toc_off = Package::read(&export(&headings, &Options { toc: false, ..Default::default() }).bytes).unwrap();
        let toc_on = Package::read(&export(&headings, &Options { toc: true, ..Default::default() }).bytes).unwrap();
        assert!(!toc_off.text(&toc_off.main_part().unwrap()).unwrap().contains("docPartGallery"));
        assert!(toc_on.text(&toc_on.main_part().unwrap()).unwrap().contains("docPartGallery"));
        let no_headings = Package::read(&export(&Document::default(), &Options { toc: true, ..Default::default() }).bytes).unwrap();
        assert!(!no_headings.text(&no_headings.main_part().unwrap()).unwrap().contains("docPartGallery"));

        let mut malformed = Package::new();
        malformed.put("word/document.xml", b"<w:document".to_vec(), None);
        assert!(docx_save_toc(&Document::default(), Some(&malformed)).is_err());
    }

    #[test]
    fn writer_toc_preserving_saves_roundtrip_source_and_explicit_intents() {
        let headings = heading_doc();
        let sdt_source = Package::read(&export(&headings, &Options { toc: true, ..Default::default() }).bytes).unwrap();
        let sdt_main = sdt_source.text(&sdt_source.main_part().unwrap()).unwrap();
        assert!(sdt_main.contains("docPartGallery"));
        assert_preserving_toc_roundtrips(sdt_source, "source SDT TOC");

        let style_source = source_with_used_toc_style(&headings);
        let style_main = style_source.text(&style_source.main_part().unwrap()).unwrap();
        assert!(!style_main.contains("docPartGallery"), "style source should not already contain an SDT TOC");
        assert!(crate::docx::source_has_toc(&style_source).unwrap(), "used TOC style should trigger regeneration");
        assert_preserving_toc_roundtrips(style_source, "source TOC style");

        let empty_source = Package::read(&export(&Document::default(), &Options::default()).bytes).unwrap();
        let raw_doc = Document {
            blocks: vec![
                headings.blocks[0].clone(),
                Block::new(BlockKind::Raw { tag: "toc".into(), xml: String::new() }, RichText::default()),
            ],
            ..Default::default()
        };
        let raw_toc = docx_save_toc(&raw_doc, Some(&empty_source)).unwrap();
        assert!(raw_toc, "Raw TOC intent");
        let raw_saved = export_preserving(&raw_doc, &Options { toc: raw_toc, ..Default::default() }, Some(&empty_source), FileKind::Docx).unwrap();
        assert_toc_saved(&raw_saved.bytes, "Raw TOC intent save");

        let default_toc = docx_save_toc(&headings, None).unwrap();
        assert!(default_toc, "source=None default");
        let default_saved = export_preserving(&headings, &Options { toc: default_toc, ..Default::default() }, None, FileKind::Docx).unwrap();
        assert_toc_saved(&default_saved.bytes, "source=None default save");

        let mut malformed = Package::new();
        malformed.put("word/document.xml", b"<w:document".to_vec(), None);
        assert!(docx_save_toc(&raw_doc, Some(&malformed)).is_err(), "source errors take precedence over Raw intent");
    }
}
