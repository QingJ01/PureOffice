//! One tab's document, whatever component draws it. [`DocView`] is the
//! per-component trait (not object safe: `open` returns `Self`); [`Doc`] is
//! the object-safe handle the shell keeps, implemented once for every
//! `Entity<D: DocView>`.

use super::{DocCommand, DocOpen, DocView, DocViewEvent, OfficeWindow, Snapshot, StatusLine};
use gpui::*;
use pureoffice_opc::Family;
use std::path::PathBuf;
use std::rc::Rc;

pub type Doc = Rc<dyn DocHandle>;

pub trait DocHandle {
    fn family(&self) -> Family;
    fn view(&self) -> AnyView;
    fn title(&self, cx: &App) -> SharedString;
    fn path(&self, cx: &App) -> Option<PathBuf>;
    fn dirty(&self, cx: &App) -> bool;
    /// See [`crate::saving::Saver::when_done`].
    fn when_saved(&self, then: crate::saving::Then, cx: &App) -> bool;
    fn modal_open(&self, cx: &App) -> bool;
    fn pending_editor_close(&self, window:&mut Window, cx:&mut App) -> bool;
    fn can_encrypt(&self, cx: &App) -> bool;
    fn encrypted(&self, cx: &App) -> bool;
    fn recovery_sensitive(&self, cx: &App) -> bool;
    fn set_password(&self, password: Option<String>, cx: &mut App);
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    fn save(&self, as_copy: bool, window: &mut Window, cx: &mut App);
    fn command(&self, command: DocCommand, window: &mut Window, cx: &mut App);
    fn pdf_bytes(&self, window: &mut Window, cx: &mut App) -> Option<Vec<u8>>;
    fn ribbon(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement>;
    fn ribbon_look(&self, cx: &mut App) -> Option<crate::ribbon::Look>;
    fn backup_snapshot(&self, cx: &App) -> Option<Snapshot>;
    fn backup_ext(&self, cx: &App) -> &'static str;
    fn status(&self, cx: &App) -> StatusLine;
    fn commands(&self, cx: &App) -> Vec<crate::ribbon::CmdInfo>;
    fn run_command(&self, id: &str, window: &mut Window, cx: &mut App);
    fn subscribe(&self, window: &mut Window, cx: &mut Context<OfficeWindow>) -> Subscription;
}

impl<D: DocView> DocHandle for Entity<D> {
    fn family(&self) -> Family {
        D::FAMILY
    }
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).title(cx)
    }
    fn path(&self, cx: &App) -> Option<PathBuf> {
        self.read(cx).path()
    }
    fn dirty(&self, cx: &App) -> bool {
        self.read(cx).dirty(cx)
    }
    fn when_saved(&self, then: crate::saving::Then, cx: &App) -> bool {
        self.read(cx).saver().is_some_and(|s| s.when_done(then))
    }
    fn modal_open(&self, cx: &App) -> bool {
        self.read(cx).modal_open(cx)
    }
    fn pending_editor_close(&self, window:&mut Window, cx:&mut App) -> bool {
        self.update(cx,|view,cx|view.pending_editor_close(window,cx))
    }
    fn can_encrypt(&self, cx: &App) -> bool {
        self.read(cx).can_encrypt(cx)
    }
    fn encrypted(&self, cx: &App) -> bool {
        self.read(cx).encrypted(cx)
    }
    fn recovery_sensitive(&self, cx: &App) -> bool { self.read(cx).recovery_sensitive(cx) }
    fn set_password(&self, password: Option<String>, cx: &mut App) {
        self.update(cx, |d, cx| d.set_password(password, cx));
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus_handle(cx)
    }
    fn save(&self, as_copy: bool, window: &mut Window, cx: &mut App) {
        self.update(cx, |d, cx| d.save(as_copy, window, cx));
        super::restore_editor_focus(window, self.entity_id(), cx);
    }
    fn command(&self, command: DocCommand, window: &mut Window, cx: &mut App) {
        self.update(cx, |d, cx| d.command(command, window, cx));
    }
    fn pdf_bytes(&self, window: &mut Window, cx: &mut App) -> Option<Vec<u8>> {
        self.update(cx, |d, cx| d.pdf_bytes(window, cx))
    }
    fn ribbon(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.update(cx, |d, cx| d.ribbon(window, cx))
    }
    fn ribbon_look(&self, cx: &mut App) -> Option<crate::ribbon::Look> {
        self.update(cx, |d, _| d.ribbon_look())
    }
    fn backup_snapshot(&self, cx: &App) -> Option<Snapshot> {
        // Recovery copies are plain files: none for a password-protected document.
        let d = self.read(cx);
        if d.recovery_sensitive(cx) { None } else { d.backup_snapshot(cx) }
    }
    fn backup_ext(&self, cx: &App) -> &'static str {
        self.read(cx).backup_ext()
    }
    fn status(&self, cx: &App) -> StatusLine {
        let d = self.read(cx);
        StatusLine { items: d.status_items(cx).into_iter().map(|s| SharedString::from(crate::fd::bi(&s))).collect(), kind: crate::settings::text(d.kind_label(cx)), save: d.save_state(cx), language: d.language_label(cx), zoom: d.zoom_pct(cx) }
    }
    fn commands(&self, cx: &App) -> Vec<crate::ribbon::CmdInfo> {
        self.read(cx).commands()
    }
    fn run_command(&self, id: &str, window: &mut Window, cx: &mut App) {
        self.update(cx, |d, cx| d.run_command(id, window, cx));
    }
    fn subscribe(&self, window: &mut Window, cx: &mut Context<OfficeWindow>) -> Subscription {
        cx.subscribe_in(self, window, |this, view, ev: &DocViewEvent, _window, cx| match ev {
            DocViewEvent::ZoomChanged => {
                #[cfg(test)]
                this.shell_zoom_events.set(this.shell_zoom_events.get()+1);
                cx.notify();
            }
            DocViewEvent::Changed => {
                this.arm_backup(cx);
                if let Some(t)=this.tabs.iter().find(|t|t.view.view().entity_id()==view.entity_id())
                    && t.view.recovery_sensitive(cx)
                    && let Err(e)=super::discard_backup(&t.backup_id) {
                        this.show_toast(crate::localized_format!("受保护文档的旧恢复副本未能清理：{}", "A previous recovery copy for a protected document could not be removed: {}", e).into(),cx);
                    }
                cx.notify();
            }
            DocViewEvent::Saved => {
                if let Some(path)=view.read(cx).path() {
                    super::push_recent(&path);
                    this.recent=super::recent_docs();
                }
                if let Some(t) = this.tabs.iter().find(|t| t.view.view().entity_id() == view.entity_id())
                    && !t.view.dirty(cx) && let Err(e)=super::discard_backup(&t.backup_id) {
                        this.show_toast(crate::localized_format!("无法清理恢复副本：{}", "Could not remove recovery copy: {}", e).into(),cx);
                    }
                this.list_backups(cx);
                // The save may have taken a while: a field in use keeps the focus.
                this.restore_document_focus(Some(view.entity_id()), false, _window, cx);
                cx.notify();
            }
            DocViewEvent::Backstage => {
                // The shell takes the keys: Esc goes back to the document.
                this.backstage = true;
                _window.focus(&this.focus);
                cx.notify();
            }
            // Esc inside the print preview's PdfView — never emitted by a tab.
            DocViewEvent::Cancel => {
                this.preview = None;
                cx.notify();
            }
            DocViewEvent::PrintPreview => this.open_print_preview(_window, cx),
            DocViewEvent::Toast(t) => {
                this.show_toast(t.clone(), cx);
                this.restore_document_focus(Some(view.entity_id()), true, _window, cx);
            }
        })
    }
}

/// Build the view for `open` in the component `family`.
pub fn open_doc(family: Family, open: &DocOpen, window: &mut Window, cx: &mut App) -> Doc {
    match family {
        Family::Sheet => Rc::new(cx.new(|cx| crate::sheet::SheetView::open(open, window, cx))),
        Family::Markdown => Rc::new(cx.new(|cx| crate::mdview::MdView::open(open, window, cx))),
        Family::Pdf => Rc::new(cx.new(|cx| crate::pdfview::PdfView::open(open, window, cx))),
        Family::Slides => Rc::new(cx.new(|cx| crate::slides::SlidesView::open(open, window, cx))),
        Family::Writer => Rc::new(cx.new(|cx| crate::writer::WriterView::open(open, window, cx))),
    }
}

/// A document read and parsed, which is all that takes long about opening
/// one: made on any thread, then shown.
pub enum Loaded {
    Writer(Box<crate::writer::docview::PreparedWriterFile>),
    Sheet(Box<Result<crate::sheet::SheetFile,String>>),
    Slides(Box<Result<crate::slides::SlidesFile,String>>),
    Markdown(Box<crate::mdview::MdFile>),
    Pdf(Box<crate::pdfview::PdfFile>),
    /// Not from a file: there is nothing to wait for.
    Other(Family, DocOpen),
}

pub fn load(open: DocOpen) -> Result<Loaded,String> {
    let (open,family)=open.prepare().map_err(|e|e.to_string())?;
    Ok(match (family,&open) {
        (Family::Markdown,DocOpen::File(p))=>Loaded::Markdown(Box::new(crate::mdview::MdFile::read(p))),
        (Family::Pdf,DocOpen::File(p))=>Loaded::Pdf(Box::new(crate::pdfview::PdfFile::read(p))),
        (_,DocOpen::File(_)|DocOpen::PreparedZip { .. }|DocOpen::DecryptedFile { .. })=>match family {
            Family::Writer=>Loaded::Writer(Box::new(crate::writer::WriterView::prepare_file_open(&open).map_err(|e|e.message)?)),
            Family::Sheet=>Loaded::Sheet(Box::new(crate::sheet::SheetFile::read(&open))),
            Family::Slides=>Loaded::Slides(Box::new(crate::slides::SlidesFile::read(&open))),
            Family::Markdown|Family::Pdf=>Loaded::Other(family,open),
        },
        _=>Loaded::Other(family,open),
    })
}

pub fn show(loaded: Loaded, window: &mut Window, cx: &mut App) -> Doc {
    match loaded {
        Loaded::Writer(f)=>Rc::new(cx.new(|cx|crate::writer::WriterView::from_prepared_file(*f,window,cx))),
        Loaded::Sheet(f)=>Rc::new(cx.new(|cx|crate::sheet::SheetView::from_file(*f,window,cx))),
        Loaded::Slides(f)=>Rc::new(cx.new(|cx|crate::slides::SlidesView::from_file(*f,window,cx))),
        Loaded::Markdown(f)=>Rc::new(cx.new(|cx|crate::mdview::MdView::from_file(*f,window,cx))),
        Loaded::Pdf(f)=>Rc::new(cx.new(|cx|crate::pdfview::PdfView::from_file(*f,window,cx))),
        Loaded::Other(family,open)=>open_doc(family,&open,window,cx),
    }
}
