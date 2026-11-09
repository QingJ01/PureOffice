//! Markdown: the block editor (from the notes app) editing a `.md` file on
//! disk. Opening parses the file into blocks; saving writes CommonMark/GFM
//! back, with local images copied into an `assets/` folder beside it.

use crate::editor::view::{Editor, EditorEvent, Mark};
use crate::editor::menus::SlashKind;
use crate::fluent;
use crate::model::Document;
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use crate::ribbon::{Cmd, Ctl, Ribbon, group, tab};
use gpui::*;
use pureoffice_opc::Family;
use std::path::PathBuf;
use std::rc::Rc;

pub struct MdView {
    pub editor: Entity<Editor>,
    pub path: Option<PathBuf>,
    pub title: String,
    pub dirty: bool,
    pub ribbon: crate::ribbon::RibbonState,
    pub note: Option<SharedString>,
    _subs: Vec<Subscription>,
}

impl MdView {
    fn build(doc: Document, path: Option<PathBuf>, title: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| Editor::new(doc, 0, crate::store::PageWidth::Standard, window, cx));
        let subs = vec![cx.subscribe_in(&editor, window, |this, _, ev: &EditorEvent, window, cx| match ev {
            EditorEvent::Changed => {
                this.dirty = true;
                cx.emit(DocViewEvent::Changed);
                cx.notify();
            }
            EditorEvent::Save => this.save(false, window, cx),
            _ => {}
        })];
        MdView { editor, path, title, dirty: false, ribbon: Default::default(), note: None, _subs: subs }
    }

    fn markdown(&self, cx: &App) -> crate::markdown::Export {
        // The file name is the title; the text holds only the blocks.
        let doc = Document { title: Default::default(), ..self.editor.read(cx).core.doc.clone() };
        crate::markdown::export(&doc, &crate::markdown::Options { assets: Some("assets"), ..Default::default() })
    }

    fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let ex = self.markdown(cx);
        let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let res = std::fs::write(&path, ex.text.as_bytes()).and_then(|_| {
            for (src, rel) in &ex.files {
                let to = dir.join(rel);
                if let Some(p) = to.parent() {
                    std::fs::create_dir_all(p)?;
                }
                if !to.exists() {
                    std::fs::copy(src, &to)?;
                }
            }
            Ok(())
        });
        match res {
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

    fn mark(&mut self, m: Mark, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.toggle_mark(m, window, cx));
    }

    fn slash(&mut self, k: SlashKind, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.run_slash(k, window, cx));
    }

    fn act(&mut self, a: Box<dyn Action>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.editor.focus_handle(cx));
        window.dispatch_action(a, cx);
    }
}

impl Focusable for MdView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl EventEmitter<DocViewEvent> for MdView {}

impl DocView for MdView {
    const FAMILY: Family = Family::Markdown;

    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let blank = || crate::settings::tr("未命名.md", "Untitled.md").to_string();
        match open {
            DocOpen::File(p) => match crate::transfer::markdown_document(p) {
                Ok(doc) => Self::build(doc, Some(p.clone()), p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(blank), window, cx),
                Err(e) => {
                    let mut v = Self::build(Document::default(), None, blank(), window, cx);
                    v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into());
                    v
                }
            },
            DocOpen::Backup(meta, bytes) => {
                let text = String::from_utf8_lossy(bytes);
                let blocks = crate::paste::markdown_to_blocks(&text, crate::paste::Off { file: true, ..Default::default() });
                let mut v = Self::build(Document { blocks, ..Default::default() }, meta.path.clone(), meta.title.clone(), window, cx);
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
        self.dirty
    }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !as_copy && let Some(p) = self.path.clone() {
            return self.save_to(p, cx);
        }
        let stem = self.title.trim_end_matches(".md").to_string();
        let rx = crate::transfer::save_path(&format!("{stem}.md"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = rx.await else { return };
            this.update(cx, |v, cx| v.save_to(path, cx)).ok();
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        if let DocCommand::Find | DocCommand::Replace = command {
            let replace = matches!(command, DocCommand::Replace);
            self.editor.update(cx, |e, cx| e.open_find(replace, window, cx));
        }
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(crate::ribbon::render(&ribbon(), self, window, cx))
    }

    fn backup_snapshot(&self, cx: &App) -> Option<Vec<u8>> {
        Some(self.markdown(cx).text.into_bytes())
    }

    fn backup_ext(&self) -> &'static str {
        "md"
    }

    fn status_items(&self, cx: &App) -> Vec<SharedString> {
        let doc = &self.editor.read(cx).core.doc;
        let words: usize = doc.blocks.iter().map(|b| crate::docinfo::word_count(&b.text.text)).sum();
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
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().bg(fluent::surface()).child(self.editor.clone())
    }
}

type C = Cmd<MdView>;

fn ribbon() -> Ribbon<MdView> {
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
            Ctl::Big(C::new("md-h2", "标题 2", "Heading 2", "text_header_1", |v, w, cx| v.slash(SlashKind::Heading(2), w, cx))),
            Ctl::Big(C::new("md-h3", "标题 3", "Heading 3", "text_header_1", |v, w, cx| v.slash(SlashKind::Heading(3), w, cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("md-ul", "无序列表", "Bullets", "text_bullet_list_ltr", |v, w, cx| v.slash(SlashKind::Bullet, w, cx))),
                Ctl::Small(C::new("md-ol", "有序列表", "Numbering", "text_number_list_ltr", |v, w, cx| v.slash(SlashKind::Ordered, w, cx))),
                Ctl::Small(C::new("md-todo", "任务列表", "Task list", "checkmark_square", |v, w, cx| v.slash(SlashKind::Todo, w, cx))),
            ]),
        ]),
        group("编辑", "Editing", "search", vec![Ctl::Big(C::new("md-find", "查找", "Find", "search", |v, w, cx| v.editor.update(cx, |e, cx| e.open_find(false, w, cx))).keys("⌘F"))]),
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
