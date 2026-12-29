//! Markdown: the block editor (from the notes app) editing a `.md` file on
//! disk. Opening parses the file into blocks; saving writes CommonMark/GFM
//! back, with local images copied into an `assets/` folder beside it.

use crate::editor::view::{Editor, EditorEvent, Mark};
use crate::editor::menus::SlashKind;
use crate::fluent;
use crate::input::{TextField, TextFieldEvent};
use crate::model::Document;
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use crate::ribbon::{Cmd, Ctl, Ribbon, group, tab};
use crate::save_conflict::FileFingerprint;
use crate::saving::{Job,Saver};
use gpui::*;
use pureoffice_opc::{Family, FileKind};
use std::path::PathBuf;
use std::rc::Rc;

pub struct MdView {
    pub editor: Entity<Editor>,
    pub path: Option<PathBuf>,
    pub title: String,
    pub dirty: bool,
    saver: Saver,
    pub ribbon: crate::ribbon::RibbonState,
    pub note: Option<SharedString>,
    source_path: Option<PathBuf>,
    original: Option<(Vec<u8>, String)>,
    /// Counts the times `original` was taken from the source.
    originals: u64,
    source: Option<Entity<TextField>>,
    /// The app's own pictures that the source, or `original`, links to in `assets/` and that no save
    /// has put there yet.
    pictures: Pictures,
    raw_edit: Option<(crate::model::BlockId,Entity<TextField>,bool)>,
    source_last: String,
    source_undo: Vec<SourceEdit>,
    source_redo: Vec<SourceEdit>,
    /// The word count of a version of `editor`'s document.
    words: std::cell::Cell<Option<(u64,usize)>>,
    source_find: Option<(Entity<TextField>,Entity<TextField>)>,
    _subs: Vec<Subscription>,
}

/// Files to copy: (where one is, its path beside the text).
type Pictures = Vec<(PathBuf, String)>;

/// One change to the source text: what was at `at`, and what is there now.
struct SourceEdit { at: usize, old: String, new: String }

/// `doc` as the text of a file in `dir`. The app's own pictures get a copy in `assets/`; any other
/// is the user's file, linked where it is. `waiting` are pictures the text may link to by itself, in
/// a source block.
fn markdown_of(doc: Document, dir: &std::path::Path, waiting: &Pictures) -> crate::markdown::Export {
    // The file name is the title; the text holds only the blocks.
    let mut ex=crate::markdown::export(&Document { title: Default::default(), ..doc }, &crate::markdown::Options { assets: Some("assets"), link_base: Some(dir), ..Default::default() });
    for (file,rel) in linked(waiting,&ex.text) { if !ex.files.iter().any(|(_,r)|*r==rel) { ex.files.push((file,rel)); } }
    ex
}

/// Those of `pictures` that `text` links to.
fn linked(pictures: &Pictures, text: &str) -> Pictures {
    pictures.iter().filter(|(_,rel)|crate::markdown::links_to(text,rel)).cloned().collect()
}

/// The pictures next to the text, in `dir`. Never over a different file.
fn write_assets(files: &Pictures, dir: &std::path::Path) -> anyhow::Result<()> {
    for (src, rel) in files {
        let to = dir.join(rel);
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p)?;
        }
        let data=std::fs::read(src)?;
        if to.exists() && std::fs::read(&to)?!=data { anyhow::bail!("Asset already exists with different content: {}",to.display()); }
        if !to.exists() { crate::store::write_atomic(&to,&data)?; }
    }
    Ok(())
}

impl MdView {
    fn build(doc: Document, path: Option<PathBuf>, title: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut e = Editor::new(doc, 0, crate::store::PageWidth::Standard, window, cx);
            e.markdown_mode = true;
            if let Some(b) = e.core.doc.blocks.first() { e.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(b.id, 0)); }
            e
        });
        let subs = vec![cx.subscribe_in(&editor, window, |this, _, ev: &EditorEvent, window, cx| match ev {
            EditorEvent::Changed => {
                this.dirty = true;
                cx.emit(DocViewEvent::Changed);
                cx.notify();
            }
            EditorEvent::Save => this.save(false, window, cx),
            EditorEvent::EditMarkdownSource(id) => this.open_raw(*id,window,cx),
            _ => {}
        })];
        let source_path=path.clone();
        MdView { editor, path, title, dirty: false, saver:Saver::default(), ribbon: Default::default(), note: None, source_path, original: None, originals: 0, source: None, pictures:vec![], raw_edit:None, source_last:String::new(), source_undo:vec![], source_redo:vec![], words:Default::default(), source_find:None, _subs: subs }
    }

    fn fingerprint(&self, cx: &App) -> String {
        crate::docxml::serialize(&self.editor.read(cx).core.doc)
    }

    /// The visual page as text, and the pictures it links to that are not beside it yet.
    fn visual_text(&self, cx: &App) -> (String,Pictures) {
        if let Some((bytes, fingerprint)) = &self.original && *fingerprint == self.fingerprint(cx) { return (String::from_utf8(bytes.clone()).unwrap_or_default(),self.pictures.clone()); }
        let ex=markdown_of(self.editor.read(cx).core.doc.clone(),self.base_dir().unwrap_or(std::path::Path::new("")),&self.pictures);
        (ex.text,ex.files)
    }

    /// The folder the text's relative links start from.
    fn base_dir(&self) -> Option<&std::path::Path> { self.source_path.as_deref().or(self.path.as_deref()).and_then(|p|p.parent()) }

    /// What builds the page to export, on any thread.
    fn html_page(&self, cx: &App) -> impl FnOnce()->String+Send+use<> {
        let fingerprint=self.fingerprint(cx);
        let doc=self.editor.read(cx).core.doc.clone();
        let content=html_export_content(
            self.source.as_ref().map(|source|source.read(cx).text.as_str()),
            self.original.as_ref().map(|(bytes,fingerprint)|(bytes.as_slice(),fingerprint.as_str())),
            &fingerprint,
            &doc,
        );
        let (title,source_path,pictures)=(self.title.strip_suffix(".md").unwrap_or(&self.title).to_string(),self.source_path.clone(),self.pictures.clone());
        move||match content {
            HtmlExportContent::Markdown(markdown)=>pureoffice_core::markdown::export_html_with_files(&markdown,&title,source_path.as_deref(),&pictures),
            HtmlExportContent::Visual(doc)=>pureoffice_core::markdown::export_html_document(&doc,&title,source_path.as_deref()),
        }
    }

    fn export_html_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.raw_edit.is_some() {self.note=Some("请先应用或取消源码块编辑 / Apply or cancel the source block edit first".into());cx.notify();return;}
        let html=self.html_page(cx)();
        match write_html_export(&path,&html,self.source_path.as_deref()) {
            Ok(())=>self.note=Some("HTML 已导出 / HTML exported".into()),
            Err(e)=>self.note=Some(crate::localized_format!("HTML 导出失败：{}", "HTML export failed: {}", e).into()),
        }
        cx.notify();
    }

    fn export_html(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.raw_edit.is_some() {self.note=Some("请先应用或取消源码块编辑 / Apply or cancel the source block edit first".into());cx.notify();return;}
        let stem=self.title.trim_end_matches(".md");
        let rx=crate::transfer::save_path(&format!("{stem}.html"),cx);
        cx.spawn_in(window,async move |this,cx| {
            let path=rx.await;
            this.update_in(cx,|view,window,cx| {
                if let Some(path)=path {view.export_html_to(path,cx);}
                crate::office::restore_editor_focus(window,cx.entity_id(),cx);
            }).ok();
        }).detach();
    }

    /// The exported page, laid out on A4 by the system's web view.
    fn export_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::printing;
        if self.raw_edit.is_some() {self.note=Some("请先应用或取消源码块编辑 / Apply or cancel the source block edit first".into());cx.notify();return;}
        if !printing::SUPPORTED {self.note=Some(crate::settings::text("当前系统不支持").into());cx.notify();return;}
        let stem=self.title.trim_end_matches(".md").to_string();
        let rx=crate::transfer::save_path(&format!("{stem}.pdf"),cx);
        cx.spawn_in(window,async move |this,cx| {
            let path=rx.await;
            let page=this.update_in(cx,|view,window,cx| {
                crate::office::restore_editor_focus(window,cx.entity_id(),cx);
                let path=path?;
                cx.notify();
                if [&view.source_path,&view.path].into_iter().flatten().any(|source|pureoffice_core::store::same_path(source,&path)) {
                    view.note=Some("不能用 PDF 覆盖正在编辑的 Markdown 文件，请换一个文件名 / The PDF cannot replace the Markdown file being edited: choose another name".into());return None;
                }
                view.note=Some(crate::settings::text("正在导出文档").into());
                Some((path,view.html_page(cx),printing::parent_of(window)))
            });
            let Ok(Some((path,page,parent)))=page else {return};
            let html=cx.background_spawn(async move {printable(&page())}).await;
            // Printed aside first: a failure leaves the file that was there.
            let aside=std::env::temp_dir().join(format!("pureoffice-{}.pdf",uuid::Uuid::new_v4()));
            let printed=printing::run(html,stem,printing::Job::Pdf(aside.clone()),parent,cx).await;
            let result=printed.and_then(|_|std::fs::read(&aside).map_err(|e|e.to_string())).and_then(|bytes|crate::store::write_atomic(&path,&bytes).map_err(|e|e.to_string()));
            let _=std::fs::remove_file(&aside);
            this.update(cx,|view,cx| {
                view.note=Some(match result {
                    Ok(())=>"PDF 已导出 / PDF exported".into(),
                    Err(e)=>crate::localized_format!("PDF 导出失败：{}", "PDF export failed: {}", e).into(),
                });
                cx.notify();
            }).ok();
        }).detach();
    }

    fn mark(&mut self, m: Mark, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_field().is_some() { self.note=Some("源码模式请直接编辑 Markdown / Edit Markdown syntax in source mode".into()); cx.notify(); return; }
        self.editor.update(cx, |e, cx| e.toggle_mark(m, window, cx));
    }

    fn slash(&mut self, k: SlashKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_field().is_some() { self.note=Some("源码模式请直接编辑 Markdown / Edit Markdown syntax in source mode".into()); cx.notify(); return; }
        self.editor.update(cx, |e, cx| e.run_slash(k, window, cx));
    }

    fn act(&mut self, a: Box<dyn Action>, window: &mut Window, cx: &mut Context<Self>) {
        let a:Box<dyn Action>=if self.editing_field().is_some() { match a.name() {
            n if n==crate::editor::keymap::Paste::name_for_type()=>Box::new(crate::input::Paste),
            n if n==crate::editor::keymap::Copy::name_for_type()=>Box::new(crate::input::Copy),
            n if n==crate::editor::keymap::Cut::name_for_type()=>Box::new(crate::input::Cut),
            _=>a,
        } } else { a };
        window.focus(&self.focus_handle(cx));
        window.dispatch_action(a, cx);
    }

    fn open_source(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.source=Some(self.new_field(text,window,cx));
    }

    fn editing_field(&self)->Option<&Entity<TextField>> {
        self.raw_edit.as_ref().map(|(_,f,_)|f).or(self.source.as_ref())
    }

    fn new_field(&mut self,text:&str,window:&mut Window,cx:&mut Context<Self>)->Entity<TextField> {
        let field=cx.new(|cx| { let mut f=TextField::new("Markdown",cx); f.multiline=true; f.wrap=true; f.mono=true; f.history_events=true; f.size=14.; f.set_text(text,cx); f });
        self.source_last=text.into(); self.source_undo.clear(); self.source_redo.clear();
        self._subs.push(cx.subscribe_in(&field,window,|v,f,ev:&TextFieldEvent,_,cx| {
            if *ev==TextFieldEvent::Changed { v.note_source_edit(&f.read(cx).text); v.dirty=true; cx.emit(DocViewEvent::Changed); cx.notify(); }
            if matches!(ev,TextFieldEvent::Undo|TextFieldEvent::Redo) { v.source_history(*ev==TextFieldEvent::Redo,cx); }
        }));
        field
    }

    fn open_raw(&mut self,id:crate::model::BlockId,window:&mut Window,cx:&mut Context<Self>) {
        if self.source.is_some() || self.raw_edit.is_some() {return;}
        let Some(text)=self.editor.read(cx).core.block(id).and_then(crate::markdown::raw_source) else {return;};
        let field=self.new_field(&text,window,cx);window.focus(&field.focus_handle(cx));
        self.raw_edit=Some((id,field,self.dirty));self.source_find=None;self.note=None;cx.notify();
    }

    fn finish_raw(&mut self,apply:bool,window:&mut Window,cx:&mut Context<Self>) {
        let Some((id,field,dirty))=self.raw_edit.take() else {return;};
        let text=field.read(cx).text.clone();self.dirty=dirty;self.source_find=None;
        if apply {self.editor.update(cx,|e,cx| {
            if e.core.block(id).and_then(crate::markdown::raw_source).as_deref()!=Some(text.as_str()) {
                e.core.checkpoint(crate::editor::core::EditKind::Other);
                if e.core.replace_markdown_source(id,&text) {e.changed(window,cx);}
            }
        });}
        self.note=None;window.focus(&self.editor.focus_handle(cx));cx.emit(DocViewEvent::Changed);cx.notify();
    }

    fn note_source_edit(&mut self, text: &str) {
        let (old,new)=crate::editor::field::difference(&self.source_last,text);
        self.source_redo.clear();
        if old.is_empty() && new.is_empty() { return; }
        let edit=SourceEdit { at:old.start, old:self.source_last[old.clone()].into(), new:text[new].into() };
        self.source_last.replace_range(old,&edit.new);
        self.source_undo.push(edit); if self.source_undo.len()>100 { self.source_undo.remove(0); }
    }

    fn source_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(source)=self.editing_field().cloned() else { return };
        if let Some(e)=if redo { self.source_redo.pop() } else { self.source_undo.pop() } {
            let (from,to)=if redo { (&e.old,&e.new) } else { (&e.new,&e.old) };
            self.source_last.replace_range(e.at..e.at+from.len(),to);
            if redo { self.source_undo.push(e); } else { self.source_redo.push(e); }
            source.update(cx,|f,cx|f.set_text(&self.source_last,cx)); self.dirty=true; cx.emit(DocViewEvent::Changed); cx.notify();
        }
    }

    fn toggle_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.raw_edit.is_some() {self.note=Some("请先应用或取消源码块编辑 / Apply or cancel the source block edit first".into());cx.notify();return;}
        self.source_find=None;
        if let Some(source)=self.source.take() {
            let text=source.read(cx).text.clone();
            let blocks=markdown_visual_blocks(&text,self.base_dir(),&self.pictures);
            // As a new revision of the same editor: it lays its rows out again only for a new one.
            self.editor.update(cx,|e,cx| { e.receive_document(&crate::editor::core::Core::new(Document { blocks,..Default::default() }),cx); if let Some(b)=e.core.doc.blocks.first() { e.core.sel=crate::editor::core::Selection::caret(crate::editor::core::Pos::new(b.id,0)); } });
            self.original=Some((text.into_bytes(),self.fingerprint(cx)));
            self.originals+=1;
            self.note=Some("普通块可直接编辑；复杂语法保留为源码块，双击编辑 / Complex syntax is preserved in editable source blocks".into());
        } else { let (text,pictures)=self.visual_text(cx); self.pictures=pictures; self.open_source(&text,window,cx); }
        window.focus(&self.focus_handle(cx)); cx.notify();
    }

    fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_field().is_none() { self.editor.update(cx,|e,cx|e.open_find(replace,window,cx)); return; }
        if self.source_find.is_none() {
            let query=cx.new(|cx|TextField::new(("查找内容","Find"), cx)); let value=cx.new(|cx|TextField::new(("替换为","Replace with"), cx));
            self._subs.push(cx.subscribe_in(&query,window,|v,_,ev:&TextFieldEvent,w,cx| { if *ev==TextFieldEvent::Submit { v.find_source(false,w,cx); } }));
            self.source_find=Some((query,value));
        }
        window.focus(&self.source_find.as_ref().unwrap().0.focus_handle(cx)); cx.notify();
    }

    fn find_source(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(source),Some((query,value)))=(self.editing_field().cloned(),&self.source_find) else { return };
        let q=query.read(cx).text.clone(); let r=value.read(cx).text.clone();
        let found=source.update(cx,|f,cx|f.find_text(&q,replace.then_some(r.as_str()),cx));
        self.note=if found { None } else { Some("未找到 / Not found".into()) }; window.focus(&source.focus_handle(cx)); cx.notify();
    }
}

impl Focusable for MdView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editing_field().map(|s|s.focus_handle(cx)).unwrap_or_else(||self.editor.focus_handle(cx))
    }
}

impl EventEmitter<DocViewEvent> for MdView {}

impl crate::compatibility::CompatibleSave for MdView {
    /// The new [`MdView::original`], unless the source gave a newer one since: [`MdView::originals`]
    /// is what it was then. `None` from source mode, which has its own text. Then the pictures that
    /// are beside the file now.
    type Extra=(Option<(Vec<u8>,String,u64)>,Pictures);
    fn saver_mut(&mut self) -> &mut Saver {&mut self.saver}
    fn edited(&mut self) -> &mut bool {&mut self.dirty}

    fn copy_to_save(&mut self, path: &std::path::Path, cx: &mut Context<Self>) -> Option<Job<Self::Extra>> {
        if self.raw_edit.is_some() {self.note=Some("请先应用或取消源码块编辑 / Apply or cancel the source block edit first".into());return None;}
        self.note=None;
        let doc=self.editor.read(cx).core.doc.clone();
        let source=self.source.as_ref().map(|s|s.read(cx).text.clone());
        let original=self.original.clone().filter(|_|self.path.as_deref()==Some(path));
        let (originals,pictures)=(self.originals,self.pictures.clone());
        let dir=path.parent().map(|p|p.to_path_buf()).unwrap_or_default();
        Some(Job {kind:FileKind::Markdown,protection:None,build:Box::new(move|| {
            if let Some(text)=source {
                let files=linked(&pictures,&text);
                write_assets(&files,&dir).map_err(|e|e.to_string())?;
                return Ok((text.into_bytes(),(None,files)));
            }
            let fingerprint=crate::docxml::serialize(&doc);
            let (bytes,files)=match original {
                Some((bytes,at)) if at==fingerprint=>{let files=linked(&pictures,&String::from_utf8_lossy(&bytes));(bytes,files)}
                _=>{
                    let ex=markdown_of(doc,&dir,&pictures);
                    if ex.missing>0 {return Err(format!("Missing {} image(s)",ex.missing));}
                    (ex.text.into_bytes(),ex.files)
                }
            };
            write_assets(&files,&dir).map_err(|e|e.to_string())?;
            Ok((bytes.clone(),(Some((bytes,fingerprint,originals)),files)))
        })})
    }

    fn save_done(&mut self, path: PathBuf, (original,saved): Self::Extra, _cx: &mut Context<Self>) {
        self.title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.source_path = Some(path.clone());
        self.path = Some(path);
        self.pictures.retain(|p|!saved.contains(p));
        if let Some((bytes, fingerprint, at)) = original && at == self.originals { self.original = Some((bytes, fingerprint)); }
    }

    fn save_failed(&mut self, e: &str, _cx: &mut Context<Self>) {
        self.note = Some(crate::localized_format!("保存失败：{}", "Save failed: {}", e).into());
    }
}

/// A file read and parsed: what [`MdView`] opens, made on any thread.
pub(crate) struct MdFile { path: PathBuf, read: Result<(Document, Vec<u8>, FileFingerprint), String> }

impl MdFile {
    pub(crate) fn read(path: &std::path::Path) -> Self { MdFile { path: path.into(), read: read_markdown(path).map_err(|e| e.to_string()) } }
}

fn blank_title() -> String { crate::settings::tr("未命名.md", "Untitled.md").to_string() }

impl MdView {
    pub(crate) fn from_file(file: MdFile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        match file.read {
            Ok((doc, bytes, fingerprint)) => {
                let title = file.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(blank_title);
                let mut v = Self::build(doc, Some(file.path), title, window, cx);
                v.saver = Saver::opened(Some(fingerprint));
                v.open_source(std::str::from_utf8(&bytes).unwrap_or_default(),window,cx);
                v.original = Some((bytes, v.fingerprint(cx)));
                v
            }
            Err(e) => {
                let mut v = Self::build(Document::default(), None, blank_title(), window, cx);
                v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into());
                v
            }
        }
    }
}

impl DocView for MdView {
    const FAMILY: Family = Family::Markdown;
    fn modal_open(&self, _cx: &App) -> bool { self.saver.pending||self.raw_edit.is_some() }

    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let blank = blank_title;
        match open {
            DocOpen::File(p) => Self::from_file(MdFile::read(p), window, cx),
            DocOpen::Backup(meta, bytes) => {
                if meta.kind=="md-recovery" && let Ok((doc,source,source_path,pictures))=read_recovery(bytes) {
                    let mut v=Self::build(doc,None,meta.title.clone(),window,cx);
                    v.source_path=recovery_source_path(source_path,meta.path.clone());
                    // The page still shows the pictures a save has copied: only an older copy goes by it.
                    v.pictures=pictures.unwrap_or_else(||if source.is_some() {v.visual_text(cx).1} else {vec![]});
                    if let Some(text)=source { v.open_source(&text,window,cx); }
                    v.dirty=true; return v;
                }
                let text = String::from_utf8_lossy(bytes);
                let mut blocks = crate::markdown::from_markdown(&text);
                if let Some(dir)=meta.path.as_ref().and_then(|p|p.parent()) { crate::transfer::resolve_images(&mut blocks,dir); }
                let mut v = Self::build(Document { blocks, ..Default::default() }, None, meta.title.clone(), window, cx);
                v.source_path=meta.path.clone();
                v.open_source(&text,window,cx);
                v.dirty = true;
                v
            }
            _ => Self::build(Document::default(), None, blank(), window, cx),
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

    fn saver(&self) -> Option<&Saver> { Some(&self.saver) }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saver.pending || !as_copy && self.saver.again() {return;}
        if !as_copy && let Some(p) = self.path.clone() {
            return crate::compatibility::request(self,p,window,cx);
        }
        let stem = self.title.trim_end_matches(".md").to_string();
        let rx = crate::transfer::save_path(&format!("{stem}.md"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let path = rx.await;
            this.update_in(cx, |v, window, cx| {
                if let Some(path)=path {crate::compatibility::request(v,path,window,cx);}
                crate::office::restore_editor_focus(window,cx.entity_id(),cx);
            }).ok();
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            DocCommand::Find | DocCommand::Replace => self.open_find(matches!(command, DocCommand::Replace),window,cx),
            DocCommand::ExportPdf => self.export_pdf(window,cx),
            _ => {}
        }
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(crate::ribbon::render(&ribbon(), self, window, cx))
    }

    fn ribbon_look(&mut self) -> Option<crate::ribbon::Look> { Some(ribbon().look(self)) }

    fn backup_snapshot(&self, cx: &App) -> Option<crate::office::Snapshot> {
        let mut doc=self.editor.read(cx).core.doc.clone();
        let raw=self.raw_edit.as_ref().map(|(id,field,_)|(*id,field.read(cx).text.clone()));
        let source=self.source.as_ref().map(|s|s.read(cx).text.clone());
        let original=if source.is_none() {self.original.clone()} else {None};
        let (source_path,pictures)=(self.source_path.clone(),self.pictures.clone());
        Some(Box::new(move|| {
            if let Some((id,text))=raw {
                let mut core=crate::editor::core::Core::new(doc);
                if !core.replace_markdown_source(id,&text) {return None;}
                doc=core.doc;
            }
            let document=crate::docxml::serialize(&doc);
            let source=source.or_else(||original.filter(|(_,f)|*f==document).and_then(|(b,_)|String::from_utf8(b).ok()));
            md_recovery_snapshot(document,source,source_path,pictures)
        }))
    }

    fn backup_ext(&self) -> &'static str {
        "md-recovery"
    }

    fn status_items(&self, cx: &App) -> Vec<SharedString> {
        let core = &self.editor.read(cx).core;
        let words = self.words.get().filter(|(at,_)|*at==core.generation).map(|(_,n)|n).unwrap_or_else(||crate::docinfo::blocks_word_count(&core.doc.blocks));
        self.words.set(Some((core.generation,words)));
        let mut v: Vec<SharedString> = self.note.iter().cloned().collect();
        v.push(crate::localized_format!("字数: {}", "Words: {}", words).into());
        v
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        "Markdown"
    }

    fn commands(&self) -> Vec<crate::ribbon::CmdInfo> {
        ribbon().infos()
    }

    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        ribbon().run(id, self, window, cx)
    }
}

impl Render for MdView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tr=crate::settings::tr;const F:Family=Family::Markdown;
        let content=if let Some((_,field,_))=&self.raw_edit {
            div().size_full().flex().flex_col().p(px(16.)).gap(px(10.))
                .child(crate::fd::message(crate::fd::Tone::Info,tr("这是保留原样的源码块（HTML、脚注或复杂语法），不会执行其中的脚本。","This block is kept as source (HTML, footnotes or complex syntax); scripts in it are not run.")))
                .child(div().id("md-raw-editor").flex_1().min_h_0().overflow_y_scroll().p(px(10.)).rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface()).child(field.clone()))
                .child(div().flex().justify_end().gap(px(8.))
                    .child(crate::fd::secondary("md-raw-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.finish_raw(false,w,cx))))
                    .child(crate::fd::primary("md-raw-apply",tr("应用","Apply"),F).on_click(cx.listener(|v,_,w,cx|v.finish_raw(true,w,cx))))).into_any_element()
        } else {match &self.source { Some(f)=>div().id("markdown-source").size_full().p(px(20.)).overflow_y_scroll().child(f.clone()).into_any_element(),None=>self.editor.clone().into_any_element() }};
        let find=self.source_find.as_ref().map(|(q,r)| div().h(px(40.)).flex().items_center().gap(px(8.)).px(px(12.)).bg(fluent::window_bg()).border_b_1().border_color(fluent::divider())
            .child(fluent::icon("search",16.,fluent::text_secondary()))
            .child(crate::fd::input(q).w(px(220.))).child(crate::fd::secondary("md-find-next",tr("查找下一个","Find next")).on_click(cx.listener(|v,_,w,cx|v.find_source(false,w,cx))))
            .child(crate::fd::input(r).w(px(220.))).child(crate::fd::secondary("md-find-replace",tr("替换","Replace")).on_click(cx.listener(|v,_,w,cx|v.find_source(true,w,cx))))
            .child(div().flex_1())
            .child(crate::fd::icon_button("md-find-close","dismiss","Close").on_click(cx.listener(|v,_,_,cx|{ v.source_find=None; cx.notify(); }))));
        let source=self.source.is_some();
        div().size_full().flex().flex_col().bg(fluent::surface()).text_color(fluent::text())
            .on_action(cx.listener(|v,_:&crate::editor::keymap::Undo,_,cx| { if v.editing_field().is_some() { v.source_history(false,cx); } else { cx.propagate(); } }))
            .on_action(cx.listener(|v,_:&crate::editor::keymap::Redo,_,cx| { if v.editing_field().is_some() { v.source_history(true,cx); } else { cx.propagate(); } }))
            .child(div().flex_none().h(px(40.)).flex().items_center().gap(px(12.)).px(px(12.)).border_b_1().border_color(fluent::divider())
                .child(crate::fd::segments().child(crate::fd::segment("md-mode-visual",tr("可视化","Visual"),!source,F).on_click(cx.listener(|v,_,w,cx|{if v.source.is_some(){v.toggle_source(w,cx);}}))).child(crate::fd::segment("md-source-toggle",tr("源码","Source"),source,F).on_click(cx.listener(|v,_,w,cx|{if v.source.is_none(){v.toggle_source(w,cx);}}))))
                .child(crate::fd::hint(if source { tr("源码模式：完整保留 Markdown 语法","Source mode: the full Markdown syntax is kept") } else { tr("复杂内容显示为源码块，双击可编辑","Complex content shows as source blocks; double-click to edit") })))
            .children(find)
            .child(div().flex_1().min_h_0().child(content))
    }
}

#[derive(serde::Serialize,serde::Deserialize)]
struct MdRecoverySnapshot {
    document:String,
    #[serde(default)]
    source:Option<String>,
    #[serde(default)]
    source_path:Option<PathBuf>,
    /// [`MdView::pictures`]. Copies from before they were kept have none.
    #[serde(default)]
    pictures:Option<Pictures>,
}

fn md_recovery_snapshot(document:String,source:Option<String>,source_path:Option<PathBuf>,pictures:Pictures)->Option<Vec<u8>> {
    serde_json::to_vec(&MdRecoverySnapshot {document,source,source_path,pictures:Some(pictures)}).ok()
}

fn recovery_source_path(source_path:Option<PathBuf>,meta_path:Option<PathBuf>)->Option<PathBuf> {
    source_path.or(meta_path)
}

pub(crate) fn read_recovery(bytes: &[u8]) -> anyhow::Result<(Document,Option<String>,Option<PathBuf>,Option<Pictures>)> {
    let snapshot:MdRecoverySnapshot=serde_json::from_slice(bytes)?;
    let doc=crate::docxml::parse(&snapshot.document)?;
    Ok((doc,snapshot.source,snapshot.source_path,snapshot.pictures))
}

type C = Cmd<MdView>;

enum HtmlExportContent { Markdown(String), Visual(Document) }

fn html_export_content(source:Option<&str>,original:Option<(&[u8],&str)>,fingerprint:&str,doc:&Document)->HtmlExportContent {
    if let Some(source)=source {return HtmlExportContent::Markdown(source.to_string());}
    if let Some((bytes,original_fingerprint))=original && original_fingerprint==fingerprint && let Ok(source)=std::str::from_utf8(bytes) {return HtmlExportContent::Markdown(source.to_string());}
    HtmlExportContent::Visual(Document {title:Default::default(),..doc.clone()})
}

#[cfg(test)]
fn html_markdown_source(source:Option<&str>,original:Option<(&[u8],&str)>,fingerprint:&str,doc:&Document)->String {
    match html_export_content(source,original,fingerprint,doc) {
        HtmlExportContent::Markdown(source)=>source,
        HtmlExportContent::Visual(doc)=>crate::markdown::source_export(&doc),
    }
}

/// The exported page for paper: always light, nothing cut off at a scrolling edge, and the local
/// pictures inside it, since the page is loaded without access to files.
fn printable(html:&str)->String {
    let html=html.replacen("color-scheme:light dark","color-scheme:light",1).replacen("\n</style>","\nbody{padding:0;max-width:none}\npre{white-space:pre-wrap;overflow:visible}\ntable{display:table;width:auto;min-width:0;overflow:visible}\nth,td{min-width:0;overflow-wrap:anywhere}\ntr,img{break-inside:avoid}\nh1,h2,h3,h4,h5,h6{break-after:avoid}\n</style>",1);
    const SRC:&str="src=\"file:";
    let mut out=String::with_capacity(html.len());let mut rest=html.as_str();
    // Quotes in the text are escaped: this is only ever an attribute.
    while let Some(at)=rest.find(SRC) {
        let from=at+"src=\"".len();let Some(len)=rest[from..].find('"') else {break};
        out.push_str(&rest[..from]);
        let url=&rest[from..from+len];
        match pureoffice_core::markdown::file_url_path(&url.replace("&amp;","&").replace("&#39;","'")).and_then(|path|crate::html::picture_uri(&path)) {
            Some(data)=>out.push_str(&data),
            None=>out.push_str(url),
        }
        rest=&rest[from+len..];
    }
    out.push_str(rest);out
}

fn write_html_export(path:&std::path::Path,html:&str,source_path:Option<&std::path::Path>)->anyhow::Result<()> {
    if source_path.is_some_and(|source|pureoffice_core::store::same_path(source,path)) {anyhow::bail!("HTML export destination is the source Markdown file");}
    crate::store::write_atomic(path,html.as_bytes())
}

fn read_markdown(path: &std::path::Path) -> anyhow::Result<(Document, Vec<u8>, FileFingerprint)> {
    let (bytes,fingerprint) = crate::save_conflict::read_file(path)?;
    let text = std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}');
    let mut blocks = crate::markdown::from_markdown(text);
    if let Some(dir) = path.parent() { crate::transfer::resolve_images(&mut blocks, dir); }
    if blocks.is_empty() { blocks.push(crate::model::Block::text("")); }
    Ok((Document { blocks, ..Default::default() }, bytes, fingerprint))
}

fn markdown_visual_blocks(source:&str,dir:Option<&std::path::Path>,pictures:&Pictures)->Vec<crate::model::Block> {
    let mut blocks=crate::markdown::from_markdown(source);
    if let Some(dir)=dir { crate::transfer::resolve_images(&mut blocks,dir); }
    if !pictures.is_empty() { waiting_images(&mut blocks,dir,pictures); }
    if blocks.is_empty() { blocks.push(crate::model::Block::text("")); }
    blocks
}

/// Links to `pictures`, which are not in `dir` yet, made links to where they are.
fn waiting_images(blocks:&mut [crate::model::Block],dir:Option<&std::path::Path>,pictures:&Pictures) {
    use crate::model::BlockKind;
    for b in blocks {
        waiting_images(&mut b.children,dir,pictures);
        match &mut b.kind {
            BlockKind::Table(t)=>for cell in t.rows.iter_mut().flatten() { waiting_images(&mut cell.blocks,dir,pictures); },
            BlockKind::Image {src,..}=>if let Some((file,_))=pictures.iter().find(|(_,rel)|dir.map_or_else(||crate::markdown::same_link(src,rel),|dir|std::path::Path::new(src)==dir.join(rel))) { *src=file.to_string_lossy().into_owned(); },
            _=>{}
        }
    }
}

fn ribbon() -> std::rc::Rc<Ribbon<MdView>> { crate::ribbon::shared(build_ribbon) }

fn build_ribbon() -> Ribbon<MdView> {
    use crate::editor::keymap as k;
    let home = tab("md-home", "开始", "Home", vec![
        group("剪贴板", "Clipboard", "clipboard_paste", vec![
            Ctl::Big(C::new("md-paste", "粘贴", "Paste", "clipboard_paste", |v, w, cx| v.act(Box::new(k::Paste), w, cx)).keys("⌘V")),
            Ctl::Col(vec![
                Ctl::Small(C::new("md-cut", "剪切", "Cut", "cut", |v, w, cx| v.act(Box::new(k::Cut), w, cx)).keys("⌘X")),
                Ctl::Small(C::new("md-copy", "复制", "Copy", "copy", |v, w, cx| v.act(Box::new(k::Copy), w, cx)).keys("⌘C")),
            ]),
        ]),
        group("文字", "Text", "text_font", vec![Ctl::Row(vec![
            Ctl::Icon(C::new("md-b", "加粗", "Bold", "text_bold", |v, w, cx| v.mark(Mark::Bold, w, cx)).keys("⌘B")),
            Ctl::Icon(C::new("md-i", "倾斜", "Italic", "text_italic", |v, w, cx| v.mark(Mark::Italic, w, cx)).keys("⌘I")),
            Ctl::Icon(C::new("md-s", "删除线", "Strikethrough", "text_strikethrough", |v, w, cx| v.mark(Mark::Strike, w, cx))),
            Ctl::Icon(C::new("md-code", "行内代码", "Inline code", "code", |v, w, cx| v.mark(Mark::Code, w, cx)).keys("⌘E")),
            Ctl::Icon(C::new("md-link", "链接", "Link", "link", |v, w, cx| v.slash(SlashKind::Link, w, cx)).keys("⌘K")),
        ])]),
        group("段落", "Paragraph", "text_paragraph", vec![
            Ctl::Big(C::new("md-p", "正文", "Text", "text_paragraph", |v, w, cx| v.slash(SlashKind::Text, w, cx))),
            Ctl::Big(C::new("md-h1", "标题 1", "Heading 1", "text_header_1", |v, w, cx| v.slash(SlashKind::Heading(1), w, cx))),
            Ctl::Big(C::new("md-h2", "标题 2", "Heading 2", "text_header_2", |v, w, cx| v.slash(SlashKind::Heading(2), w, cx))),
            Ctl::Big(C::new("md-h3", "标题 3", "Heading 3", "text_header_3", |v, w, cx| v.slash(SlashKind::Heading(3), w, cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("md-ul", "无序列表", "Bullets", "text_bullet_list_ltr", |v, w, cx| v.slash(SlashKind::Bullet, w, cx))),
                Ctl::Small(C::new("md-ol", "有序列表", "Numbering", "text_number_list_ltr", |v, w, cx| v.slash(SlashKind::Ordered, w, cx))),
                Ctl::Small(C::new("md-todo", "任务列表", "Task list", "checkmark_square", |v, w, cx| v.slash(SlashKind::Todo, w, cx))),
            ]),
        ]),
        group("编辑", "Editing", "search", vec![Ctl::Big(C::new("md-find", "查找", "Find", "search", |v, w, cx| v.open_find(false,w,cx)).keys("⌘F"))]),
        group("导出", "Export", "document", vec![Ctl::Big(C::new("md-export-html", "导出 HTML", "Export HTML", "document", |v, w, cx| v.export_html(w,cx)))]),
    ]);
    let insert = tab("md-insert", "插入", "Insert", vec![group("块", "Blocks", "add", vec![
        Ctl::Big(C::new("md-table", "表格", "Table", "table", |v, w, cx| v.slash(SlashKind::Table, w, cx))),
        Ctl::Big(C::new("md-image", "图片", "Image", "image", |v, w, cx| v.slash(SlashKind::Image, w, cx))),
        Ctl::Big(C::new("md-codeblock", "代码块", "Code block", "code", |v, w, cx| v.slash(SlashKind::Code, w, cx))),
        Ctl::Big(C::new("md-quote", "引用", "Quote", "text_quote", |v, w, cx| v.slash(SlashKind::Quote, w, cx))),
        Ctl::Big(C::new("md-hr", "分隔线", "Divider", "line_horizontal_1", |v, w, cx| v.slash(SlashKind::Divider, w, cx))),
        Ctl::Big(C::new("md-math", "公式", "Equation", "math_formula", |v, w, cx| v.slash(SlashKind::Formula, w, cx))),
    ])]);
    Ribbon { family: Family::Markdown, tabs: vec![home, insert], file: Rc::new(|_v: &mut MdView, _, _, cx| cx.emit(DocViewEvent::Backstage)), state: |v| &mut v.ribbon }
}

#[cfg(test)]
mod tests {
    use super::{html_export_content, html_markdown_source, markdown_visual_blocks, md_recovery_snapshot, read_markdown, read_recovery, recovery_source_path, ribbon, write_html_export, HtmlExportContent};
    use crate::editor::menus::SlashKind;
    #[test]
    fn markdown_file_keeps_matching_heading_and_original_bytes() {
        let dir = std::env::temp_dir().join(format!("pureoffice-md-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Title.md");
        let source = b"\xef\xbb\xbf# Title\r\n\r\n- [x] done\r\n\r\n[^1]: footnote\r\n";
        std::fs::write(&path, source).unwrap();
        let (doc, bytes, _) = read_markdown(&path).unwrap();
        assert_eq!(bytes, source);
        assert_eq!(doc.blocks[0].text.text, "Title");
        assert!(matches!(doc.blocks[0].kind, crate::model::BlockKind::Heading { level: 1, .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn markdown_menu_excludes_lossy_blocks() {
        for k in [SlashKind::Countdown, SlashKind::Reminder, SlashKind::Button, SlashKind::Grid, SlashKind::Callout] { assert!(!k.markdown()); }
        for k in [SlashKind::Table, SlashKind::Code, SlashKind::Todo, SlashKind::Image] { assert!(k.markdown()); }
    }

    impl super::MdView {
        /// Types `text` at the end, in the source or on the visual page.
        pub(crate) fn append_for_test(&mut self,text:&str,window:&mut gpui::Window,cx:&mut gpui::Context<Self>) {
            if let Some(f)=self.source.clone() { f.update(cx,|f,cx| { let all=format!("{}\n{text}\n",f.text); f.set_text(&all,cx); cx.emit(crate::input::TextFieldEvent::Changed); }); return; }
            self.editor.update(cx,|e,cx| { e.core.checkpoint(crate::editor::core::EditKind::Other); e.core.doc.blocks.push(crate::model::Block::text(text)); e.core.dirty=true; e.changed(window,cx); });
        }
        pub(crate) fn switch_for_test(&mut self,window:&mut gpui::Window,cx:&mut gpui::Context<Self>) { self.toggle_source(window,cx); }
    }

    #[gpui::test]
    fn source_history_keeps_changes_and_brings_back_every_version(cx:&mut gpui::TestAppContext) {
        use crate::office::{DocOpen,DocView};
        let path=std::env::temp_dir().join(format!("pureoffice-md-undo-{}.md",uuid::Uuid::new_v4()));
        std::fs::write(&path,"# 标题\n\n正文 👍 text\n").unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|super::MdView::open(&DocOpen::File(path.clone()),window,cx));
        let field=view.read_with(cx,|v,_|v.source.clone().unwrap());
        let text=|cx:&mut gpui::VisualTestContext|field.read_with(cx,|f,_|f.text.clone());
        let mut versions=vec![text(cx)];
        for i in 0..130 {
            let last=versions.last().unwrap();
            let at=|n:usize|last.floor_char_boundary(n%(last.len()+1));
            let (a,b)=(at(i*37),at(i*37+i%5));
            field.update(cx,|f,cx|f.replace_range(a.min(b)..a.max(b),["字","","ab\n","👍","标题"][i%5],cx));
            cx.run_until_parked();
            if text(cx)!=*last {versions.push(text(cx));}
        }
        for redo in [false,true,false] {
            let mut kept:Vec<_>=versions[versions.len()-101..].to_vec();
            if !redo {kept.reverse();}
            for want in &kept[1..] {
                view.update(cx,|v,cx|v.source_history(redo,cx));
                assert_eq!(text(cx),*want);
            }
            view.update(cx,|v,cx|v.source_history(redo,cx));
            assert_eq!(text(cx),*kept.last().unwrap(),"a hundred steps and no more");
        }
        // A new edit after an undo ends the versions that came after it.
        field.update(cx,|f,cx|f.replace_range(0..0,"x",cx));cx.run_until_parked();
        view.update(cx,|v,cx|v.source_history(true,cx));
        assert!(text(cx).starts_with('x'));
        std::fs::remove_file(path).unwrap();
    }

    /// The recovery copy holds what is on screen when it is taken: the open
    /// source, the block whose source is being edited, or the file as read
    /// while the document still says the same.
    /// The source changed while the file was written: the next save writes what it says now.
    #[gpui::test]
    fn a_save_keeps_the_source_changed_meanwhile(cx:&mut gpui::TestAppContext) {
        use crate::office::{DocOpen,DocView};
        let path=std::env::temp_dir().join(format!("pureoffice-md-save-{}.md",uuid::Uuid::new_v4()));
        std::fs::write(&path,"a _word_\n").unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|super::MdView::open(&DocOpen::File(path.clone()),window,cx));
        let read=||std::fs::read_to_string(&path).unwrap();
        for (old,new) in [("_word_","*word*"),("*word*","_word_")] {
            view.update_in(cx,|v,window,cx| {
                v.switch_for_test(window,cx);
                v.save(false,window,cx);
                v.switch_for_test(window,cx);
                v.source.clone().unwrap().update(cx,|f,cx| { let text=f.text.replace(old,new); f.set_text(&text,cx); cx.emit(crate::input::TextFieldEvent::Changed); });
            });
            view.update_in(cx,|v,window,cx|v.switch_for_test(window,cx));
            cx.run_until_parked();
            assert_eq!(read(),format!("a {old}\n"));
            view.read_with(cx,|v,cx|assert!(v.dirty(cx)));
            view.update_in(cx,|v,window,cx|v.save(false,window,cx));
            cx.run_until_parked();
            assert_eq!(read(),format!("a {new}\n"));
            // Nothing newer: the text written is kept as it is.
            view.update_in(cx,|v,window,cx|v.save(false,window,cx));
            cx.run_until_parked();
            assert_eq!(read(),format!("a {new}\n"));
            view.update_in(cx,|v,window,cx|v.switch_for_test(window,cx));
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[gpui::test]
    fn recovery_copies_hold_the_page_the_source_and_the_open_block(cx:&mut gpui::TestAppContext) {
        use crate::office::{DocOpen,DocView};
        let path=std::env::temp_dir().join(format!("pureoffice-md-copy-{}.md",uuid::Uuid::new_v4()));
        let file="# 标题\r\n\r\n正文\r\n";std::fs::write(&path,file).unwrap();
        let open=DocOpen::File(path.clone());
        let (view,cx)=cx.add_window_view(|w,cx|super::MdView::open(&open,w,cx));
        std::fs::remove_file(&path).unwrap();
        let taken=|cx:&mut gpui::VisualTestContext| {
            let build=view.read_with(cx,|v,cx|v.backup_snapshot(cx).unwrap());
            // Later changes are not in it.
            let kept=view.read_with(cx,|v,cx|v.editor.read(cx).core.doc.clone());
            view.update(cx,|v,cx|v.editor.update(cx,|e,_|e.core.doc.blocks.push(crate::model::Block::text("later"))));
            let (doc,source,base,_)=read_recovery(&std::thread::spawn(build).join().unwrap().unwrap()).unwrap();
            view.update(cx,|v,cx|v.editor.update(cx,|e,_|e.core.doc=kept));
            assert_eq!(base.as_ref(),Some(&path));
            (crate::markdown::raw_source(doc.blocks.last().unwrap()).unwrap_or_else(||doc.blocks.last().unwrap().text.text.clone()),source)
        };
        assert_eq!(taken(cx),("正文".into(),Some(file.into())));
        view.update(cx,|v,cx|v.source.as_ref().unwrap().clone().update(cx,|f,cx|f.set_text("# 改过",cx)));
        assert_eq!(taken(cx).1.as_deref(),Some("# 改过"));
        view.update(cx,|v,_|v.source=None);
        assert_eq!(taken(cx),("正文".into(),Some(file.into())),"unchanged: the file as it was read");
        let id=view.update(cx,|v,cx|v.editor.update(cx,|e,_|{let b=crate::markdown::source_block("<b>原样</b>");let id=b.id;e.core.doc.blocks.push(b);id}));
        assert_eq!(taken(cx),("<b>原样</b>".into(),None));
        view.update_in(cx,|v,w,cx|{v.open_raw(id,w,cx);v.raw_edit.as_ref().unwrap().1.clone().update(cx,|f,cx|f.set_text("<i>还没应用</i>",cx));});
        assert_eq!(taken(cx),("<i>还没应用</i>".into(),None));
    }

    /// Editing the visual page of a file with pictures beside it saves their links as they were.
    #[gpui::test]
    fn pictures_beside_the_file_keep_their_links_when_the_visual_page_is_saved(cx:&mut gpui::TestAppContext) {
        use crate::office::{DocOpen,DocView};
        let dir=std::env::temp_dir().join(format!("pureoffice-md-pictures-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("图 片")).unwrap();
        std::fs::write(dir.join("图 片/a.png"),b"picture").unwrap();
        let path=dir.join("a.md");let file="![说明](图%20片/a.png)\n\n<b>原样</b>\n\n![](gone.png)\n";
        std::fs::write(&path,file).unwrap();
        let (view,cx)=cx.add_window_view(|w,cx|super::MdView::open(&DocOpen::File(path.clone()),w,cx));
        view.update_in(cx,|v,w,cx| {
            v.switch_for_test(w,cx);
            let doc=&v.editor.read(cx).core.doc;
            assert!(matches!(&doc.blocks[0].kind,crate::model::BlockKind::Image {src,caption,..} if std::path::Path::new(src)==dir.join("图 片/a.png")&&caption.as_deref()==Some("说明")),"{:?}",doc.blocks[0]);
            assert_eq!(crate::markdown::raw_source(&doc.blocks[1]).unwrap().trim(),"<b>原样</b>");
            v.append_for_test("新的一段",w,cx);
        });
        view.update_in(cx,|v,w,cx|v.save(false,w,cx));
        cx.run_until_parked();
        view.read_with(cx,|v,cx|assert!(!v.dirty(cx)&&v.note.is_none(),"{:?}",v.note));
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim_end().replace("\n\n\n","\n\n"),format!("{file}\n新的一段"));
        assert!(!dir.join("assets").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A picture put in on the visual page is copied beside the file however the page is saved, and
    /// is found before that too: back on the visual page and in an exported page.
    #[gpui::test]
    fn a_picture_put_in_is_kept_when_the_source_is_saved(cx:&mut gpui::TestAppContext) {
        use crate::office::{DocOpen,DocView};
        let dir=std::env::temp_dir().canonicalize().unwrap().join(format!("pureoffice md put in {}",uuid::Uuid::new_v4()));
        // The picture goes into the library, as one the user puts in does.
        std::env::var_os("PURE_OFFICE_HOME").expect("PURE_OFFICE_HOME must isolate Markdown test data");
        let mut png=std::io::Cursor::new(vec![]);image::RgbImage::new(2,2).write_to(&mut png,image::ImageFormat::Png).unwrap();let png=png.into_inner();
        let block=crate::editor::image::image_block_from(&png,"png").unwrap();
        let crate::model::BlockKind::Image {src,..}=&block.kind else {unreachable!()};
        let own=std::path::PathBuf::from(src);let link=format!("assets/{}",own.file_name().unwrap().to_str().unwrap());
        let picture=|v:&super::MdView,cx:&gpui::App|v.editor.read(cx).core.doc.blocks.iter().find_map(|b|match &b.kind {crate::model::BlockKind::Image {src,..}=>Some(std::path::PathBuf::from(src)),_=>None});
        // What happens between leaving the visual page and saving: nothing, a look at the visual page, an
        // edit there, an edit of the source, the link taken out of it.
        for (n,titled) in (0..5).flat_map(|n|[(n,true),(n,false)]) {
            let at=dir.join(format!("{n}-{titled}"));std::fs::create_dir_all(&at).unwrap();
            let path=at.join("a.md");std::fs::write(&path,"正文\n").unwrap();
            let open=if titled {DocOpen::File(path.clone())} else {DocOpen::Blank};
            let (view,cx)=cx.add_window_view(|w,cx|super::MdView::open(&open,w,cx));
            view.update_in(cx,|v,w,cx| {
                if titled {v.switch_for_test(w,cx);}
                v.editor.update(cx,|e,cx| {
                    e.core.checkpoint(crate::editor::core::EditKind::Other);e.core.doc.blocks.push(block.clone());e.core.dirty=true;e.changed(w,cx);
                });
                v.switch_for_test(w,cx);
                assert!(v.source.as_ref().unwrap().read(cx).text.contains(&link),"{}",v.source.as_ref().unwrap().read(cx).text);
                let html=v.html_page(cx)();
                assert!(super::printable(&html).contains("src=\"data:image/png;"),"{html}");
                if n==1||n==2 {v.switch_for_test(w,cx);assert_eq!(std::fs::read(picture(v,cx).unwrap()).unwrap(),png);}
                if n==2||n==3 {v.append_for_test("后来",w,cx);}
                if n==4 {v.source.as_ref().unwrap().clone().update(cx,|f,cx| {f.set_text("没有图片\n",cx);cx.emit(crate::input::TextFieldEvent::Changed);});}
            });
            // A recovered copy knows the picture too, also one taken before they were kept in it.
            let recovered=|old:bool,cx:&mut gpui::VisualTestContext| {
                let mut bytes=view.read_with(cx,|v,cx|v.backup_snapshot(cx).unwrap())().unwrap();
                if old {let mut json:serde_json::Value=serde_json::from_slice(&bytes).unwrap();json.as_object_mut().unwrap().remove("pictures").unwrap();bytes=serde_json::to_vec(&json).unwrap();}
                let meta=crate::office::BackupMeta {id:"put-in".into(),title:"a.md".into(),path:view.read_with(cx,|v,_|v.path.clone()),saved_at:0,kind:"md-recovery".into()};
                view.update_in(cx,|_,w,cx|gpui::AppContext::new(cx,|cx|super::MdView::open(&DocOpen::Backup(meta,bytes),w,cx)))
            };
            if n==0 {
                let waiting=view.read_with(cx,|v,_|v.pictures.clone());assert_eq!(waiting.len(),1);
                for old in [false,true] {let back=recovered(old,cx);back.read_with(cx,|v,_|assert_eq!(v.pictures,waiting,"{old}"));}
            }
            view.update_in(cx,|v,w,cx|v.save(false,w,cx));cx.run_until_parked();
            if !titled {cx.simulate_new_path_selection(|_|Some(path.clone()));cx.run_until_parked();}
            view.read_with(cx,|v,cx|assert!(!v.dirty(cx)&&v.path.as_ref()==Some(&path),"{n} {titled}: {:?}",v.note));
            let text=std::fs::read_to_string(&path).unwrap();
            assert_eq!(text.contains(&link),n!=4,"{n} {titled}: {text}");
            assert_eq!(std::fs::read(at.join(&link)).ok(),(n!=4).then(||png.clone()),"{n} {titled}");
            // The copy is the file's own from now on: changing it does not stop the next save.
            if n==0 {
                std::fs::write(at.join(&link),b"touched up").unwrap();
                view.update_in(cx,|v,w,cx|v.append_for_test("再改",w,cx));
                // Nor does a recovered copy go back to the one in the library.
                recovered(false,cx).update_in(cx,|v,_,cx| {
                    assert!(v.source.is_some()&&v.pictures.is_empty(),"{:?}",v.pictures);
                    let html=v.html_page(cx)();
                    assert!(html.contains(&link)&&!html.contains(crate::store::Store::root_dir().to_str().unwrap()),"{html}");
                });
                view.update_in(cx,|v,w,cx|v.save(false,w,cx));cx.run_until_parked();
                view.read_with(cx,|v,cx|assert!(!v.dirty(cx),"{:?}",v.note));
                assert!(std::fs::read_to_string(&path).unwrap().contains("再改"));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();std::fs::remove_file(own).unwrap();
    }

    /// 导出为 PDF from the 文件 page, for a saved file, one that never was, and a page being edited.
    #[gpui::test]
    fn the_pdf_command_asks_where_to_save(cx:&mut gpui::TestAppContext) {
        use crate::office::{DocCommand,DocOpen,DocView};
        let path=std::env::temp_dir().join(format!("pureoffice-md-pdf-{}.md",uuid::Uuid::new_v4()));
        std::fs::write(&path,"# 标题\n").unwrap();
        for open in [DocOpen::File(path.clone()),DocOpen::Blank] {
            let (view,cx)=cx.add_window_view(|w,cx|super::MdView::open(&open,w,cx));
            for _ in 0..2 {
                view.update_in(cx,|v,w,cx| {v.switch_for_test(w,cx);v.note=None;v.command(DocCommand::ExportPdf,w,cx);});
                cx.run_until_parked();
                if crate::printing::SUPPORTED {
                    assert!(cx.did_prompt_for_new_path());
                    cx.simulate_new_path_selection(|_|None);cx.run_until_parked();
                    view.read_with(cx,|v,_|assert!(v.note.is_none(),"cancelled: nothing to say"));
                    // The file being edited is not replaced, whatever its path is spelled like.
                    if view.read_with(cx,|v,_|v.path.is_some()) {
                        let alias=path.parent().unwrap().join(".").join(path.file_name().unwrap());
                        view.update_in(cx,|v,w,cx|v.command(DocCommand::ExportPdf,w,cx));cx.run_until_parked();
                        cx.simulate_new_path_selection(|_|Some(alias.clone()));cx.run_until_parked();
                        view.read_with(cx,|v,_|assert!(v.note.as_ref().is_some_and(|n|n.contains("Markdown"))));
                        assert_eq!(std::fs::read_to_string(&path).unwrap(),"# 标题\n");
                    }
                } else { view.read_with(cx,|v,_|assert!(v.note.is_some())); }
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_printed_page_is_light_and_holds_its_pictures() {
        let dir=std::env::temp_dir().join(format!("pureoffice-md-print-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a&b.png"),b"\x89PNG\r\n\x1a\n").unwrap();std::fs::write(dir.join("secret.txt"),b"secret").unwrap();
        let source="![甲](a&b.png) ![乙](secret.txt) ![丙](gone.png)\n\n`src=\"file:///x\"`\n";
        let html=crate::markdown::export_html(source,"Print",Some(&dir.join("a.md")));
        assert!(html.contains("color-scheme:light dark"));
        let page=super::printable(&html);
        assert!(page.contains("color-scheme:light;")&&page.contains("white-space:pre-wrap"),"{page}");
        assert!(page.contains("src=\"data:image/png;base64,iVBORw0KGgo=\" alt=\"甲\""),"{page}");
        assert!(page.contains("secret.txt\" alt=\"乙\"")&&page.contains("gone.png\" alt=\"丙\"")&&page.contains("src=&quot;file:///x&quot;"),"only pictures are read: {page}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Everything typed in the source shows the first time it is switched to the visual page, and
    /// after every later edit of the source.
    #[gpui::test]
    fn switching_to_the_visual_page_shows_what_the_source_says(cx:&mut gpui::TestAppContext) {
        use crate::office::{DocOpen,DocView};
        cx.update(crate::input::bind_keys);
        let (view,cx)=cx.add_window_view(|w,cx|super::MdView::open(&DocOpen::Blank,w,cx));
        let draw=|cx:&mut gpui::VisualTestContext| { cx.run_until_parked(); cx.update(|w,app|w.draw(app).clear()); };
        draw(cx);
        for (source,blocks) in [("# 标题\n\n第一段\n\n- 甲\n- 乙\n",4),("只有一段\n",1),("",1),("# 甲\n\n乙\n",2)] {
            view.update_in(cx,|v,w,cx| { v.toggle_source(w,cx); v.source.as_ref().unwrap().update(cx,|f,cx|f.set_text(source,cx)); });
            draw(cx);
            view.update_in(cx,|v,w,cx|v.toggle_source(w,cx));
            draw(cx);
            // The list's rows: the header, the blocks, the space after them.
            let rows=view.read_with(cx,|v,cx| { let e=v.editor.read(cx); assert_eq!(e.core.doc.blocks.len(),blocks,"{source}"); e.list.item_count() });
            assert_eq!(rows,blocks+2,"{source:?}");
        }
    }

    #[test]
    fn markdown_recovery_preserves_source_and_resolved_images() {
        let source="\u{feff}# 标题\r\n\r\n[^1]: 原始脚注\r\n";
        let doc=crate::docxml::parse("<title></title>\n<image src=\"/isolated/assets/picture.png\"/>\n").unwrap();
        let bytes=serde_json::to_vec(&serde_json::json!({"document":crate::docxml::serialize(&doc),"source":source})).unwrap();
        let (back,raw,source_path,pictures)=read_recovery(&bytes).unwrap();
        assert_eq!(crate::docxml::serialize(&back),crate::docxml::serialize(&doc)); assert_eq!(raw.as_deref(),Some(source));
        assert_eq!((source_path.as_ref(),pictures),(None,None));
        let legacy_path=std::path::PathBuf::from("/legacy/source.md");
        assert_eq!(recovery_source_path(source_path,Some(legacy_path.clone())),Some(legacy_path));
        assert!(read_recovery(b"{\"document\":123}").is_err());
    }

    #[test]
    fn markdown_recovery_keeps_source_base_across_repeated_roundtrips() {
        let dir=std::env::temp_dir().join(format!("pureoffice-md-recovery-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let source_path=dir.join("source.md");
        std::fs::write(&source_path,b"# Original source\n").unwrap();
        let doc=crate::model::Document {blocks:vec![crate::model::Block::text("Recovered")],..Default::default()};
        let first=md_recovery_snapshot(crate::docxml::serialize(&doc),Some("# Original source\n".into()),Some(source_path.clone()),vec![]).unwrap();
        let (restored,source,path,_)=read_recovery(&first).unwrap();
        let first_base=recovery_source_path(path,Some(source_path.clone()));
        assert_eq!(first_base.as_deref(),Some(source_path.as_path()));

        let second=md_recovery_snapshot(crate::docxml::serialize(&restored),source,first_base,vec![]).unwrap();
        let (restored_again,source_again,path_again,_)=read_recovery(&second).unwrap();
        assert_eq!(crate::docxml::serialize(&restored_again),crate::docxml::serialize(&doc));
        assert_eq!(source_again.as_deref(),Some("# Original source\n"));
        let recovered_base=recovery_source_path(path_again,None);
        assert_eq!(recovered_base.as_deref(),Some(source_path.as_path()));
        assert_eq!(write_html_export(&source_path,"<!doctype html>",recovered_base.as_deref()).unwrap_err().to_string(),"HTML export destination is the source Markdown file");
        assert_eq!(std::fs::read(&source_path).unwrap(),b"# Original source\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recovered_markdown_images_resolve_before_visual_edit_and_html_export() {
        let dir=std::env::temp_dir().join(format!("pureoffice-md-visual-{}",uuid::Uuid::new_v4()));
        let image_dir=dir.join("images with spaces");
        std::fs::create_dir_all(&image_dir).unwrap();
        let source_path=dir.join("source.md");
        let image_path=image_dir.join("image file.png");
        std::fs::write(&source_path,b"# Recovery\n").unwrap();
        std::fs::write(&image_path,b"image").unwrap();
        let encoded=image_path.to_string_lossy().replace(' ',"%20");
        let source=format!("# Recovery\n\n![]({encoded})\n");
        let mut blocks=markdown_visual_blocks(&source,Some(&dir),&vec![]);
        let resolved=blocks.iter().find_map(|block|match &block.kind {
            crate::model::BlockKind::Image {src,..}=>Some(src.as_str()),
            _=>None,
        }).unwrap();
        assert_eq!(resolved,image_path.to_string_lossy().as_ref());
        blocks.push(crate::model::Block::text("Edited after recovery"));
        let doc=crate::model::Document {blocks,..Default::default()};
        let html=crate::markdown::export_html_document(&doc,"Recovery",Some(&source_path));
        // file:///C:/… on Windows, file:///… elsewhere.
        let url_path=image_path.to_string_lossy().replace('\\',"/").replace(' ',"%20");
        let expected=if url_path.as_bytes().get(1)==Some(&b':') {format!("file:///{url_path}")} else {format!("file://{url_path}")};
        assert!(html.contains(&format!("src=\"{expected}\"")),"{html}");
        assert!(!html.contains("%2520"),"{html}");
        assert!(html.contains("Edited after recovery"),"{html}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recovered_file_urls_separate_uri_fragments_from_native_filename_chars() {
        fn file_url(path:&std::path::Path)->String {
            let path=path.to_string_lossy().replace('\\',"/");
            let mut encoded=String::new();
            for byte in path.bytes() {
                if byte.is_ascii_alphanumeric()||matches!(byte,b'-'|b'.'|b'_'|b'~'|b'/'|b':') {encoded.push(char::from(byte));}
                else {encoded.push_str(&format!("%{byte:02X}"));}
            }
            if encoded.as_bytes().get(1)==Some(&b':') {format!("file:///{encoded}")} else {format!("file://{encoded}")}
        }
        let dir=std::env::temp_dir().join(format!("pureoffice-md-file-url-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let source_path=dir.join("source.md");
        let image=dir.join("image.png");
        let hash_image=dir.join("image#fragment.png");
        let percent_image=dir.join("image%23.png");
        std::fs::write(&source_path,b"").unwrap();
        for path in [&image,&hash_image,&percent_image] {std::fs::write(path,b"image").unwrap();}
        let image_url=format!("{}?download=1#view",file_url(&image));
        let hash_url=file_url(&hash_image);
        let percent_url=file_url(&percent_image);
        let source=format!("![]({image_url})\n\n![]({hash_url})\n\n![]({percent_url})\n");
        let blocks=markdown_visual_blocks(&source,Some(&dir),&vec![]);
        let resolved:Vec<_>=blocks.iter().filter_map(|block|match &block.kind {
            crate::model::BlockKind::Image {src,..}=>Some(src.clone()),
            _=>None,
        }).collect();
        assert_eq!(resolved,vec![
            image.to_string_lossy().into_owned(),
            hash_image.to_string_lossy().into_owned(),
            percent_image.to_string_lossy().into_owned(),
        ]);
        let doc=crate::model::Document {blocks,..Default::default()};
        let html=crate::markdown::export_html_document(&doc,"File URLs",Some(&source_path));
        for path in [&image,&hash_image,&percent_image] {
            assert!(html.contains(&format!("src=\"{}\"",file_url(path))),"{html}");
        }
        assert!(!html.contains("download=1"),"{html}");
        assert!(!html.contains("#view"),"{html}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn html_export_uses_active_source_or_preserves_unchanged_markdown() {
        let doc=crate::model::Document {title:crate::model::RichText::plain("Document title"),blocks:crate::markdown::from_markdown("# Edited\n\nText\n"),..Default::default()};
        let fingerprint=crate::docxml::serialize(&doc);
        assert_eq!(html_markdown_source(Some("# Unsaved source\n"),None,&fingerprint,&doc),"# Unsaved source\n");
        assert_eq!(html_markdown_source(None,Some((b"# Original\r\n",&fingerprint)),&fingerprint,&doc),"# Original\r\n");
        assert_eq!(html_markdown_source(None,Some((b"# Original\n","other")),&fingerprint,&doc),"# Edited\n\nText\n");
        assert!(matches!(html_export_content(Some("# Unsaved source\n"),None,&fingerprint,&doc),HtmlExportContent::Markdown(_)));
        assert!(matches!(html_export_content(None,Some((b"# Original\r\n",&fingerprint)),&fingerprint,&doc),HtmlExportContent::Markdown(_)));
        assert!(matches!(html_export_content(None,Some((b"# Original\n","other")),&fingerprint,&doc),HtmlExportContent::Visual(_)));
    }

    #[test]
    fn html_export_command_is_registered_for_search() {
        assert!(ribbon().infos().iter().any(|command|command.id=="md-export-html"));
    }

    #[test]
    fn html_export_write_failure_is_returned_without_replacing_destination() {
        let dir=std::env::temp_dir().join(format!("pureoffice-md-html-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(write_html_export(&dir,"<!doctype html>",None).is_err());
        assert!(dir.is_dir());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn html_export_refuses_source_alias_and_preserves_original_bytes() {
        let dir=std::env::temp_dir().join(format!("pureoffice-md-html-source-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        let source=dir.join("source.md");
        let alias=dir.join("nested/../source.md");
        let original=b"# original markdown\r\n";
        std::fs::write(&source,original).unwrap();
        assert!(write_html_export(&alias,"<!doctype html>",Some(&source)).is_err());
        assert_eq!(std::fs::read(&source).unwrap(),original);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
