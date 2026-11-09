//! The PureOffice-style office shell: one window, a strip of document
//! tabs on top, a start page with 新建/最近使用/模板/文档恢复 on the left,
//! and a status bar under an open document.
//!
//! The document view itself is abstracted behind [`DocView`]: the shell does
//! not know `writer::WriterView` yet (that lands with the writer milestone),
//! so every tab only sees the trait. `stub::StubDoc` is the interim
//! implementation the harness can launch; `impl DocView for WriterView` is
//! all the wiring needs later.
//!
//! Layout mirrors the binary evidence (`src/office/mod.rs` symbols):
//! `OfficeWindow`, `TabTip`, actions `NewDoc, OpenDoc, OpenFile, SaveDoc,
//! PrevTab, NextTab, CloseTab, OpenNotes, ImportDocx, ExportPdf, …`.

#[allow(dead_code)]
mod stub;
#[allow(unused_imports)]
pub use stub::StubDoc;

use crate::theme::{self, Theme, craft, c};
use crate::ui::{TipExt, TitleBarExt, icon, ui_text};
use gpui::{prelude::FluentBuilder, *};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Shown in the tab strip's trailing corner and on the About card.
pub const APP_NAME: &str = "PureOffice";
/// 自动备份间隔 (文档恢复). Overridable for tests: `PURE_OFFICE_AUTOSAVE_SECS`.
const BACKUP_SECS: u64 = 30;
const NAV_W: f32 = 208.;
/// The strip reserves space for the macOS traffic lights.
const TRAFFIC_GAP: f32 = if cfg!(target_os = "macos") { 76. } else { 8. };

actions!(
    office,
    [
        /// 新建（空白文档）.
        NewDoc,
        /// 打开…（系统文件面板）.
        OpenDoc,
        /// Same as OpenDoc; kept for menu parity with the reference binary.
        OpenFile,
        /// 从模板新建… → the start page's 模板 section.
        NewFromTemplate,
        /// 保存 ⌘S.
        SaveDoc,
        /// 另存为… ⇧⌘S.
        SaveDocAs,
        /// 导入 DOCX….
        ImportDocx,
        /// 输出为 PDF… ⇧⌘P.
        ExportPdf,
        /// 打印… ⌘P.
        PrintDoc,
        /// 文档信息….
        DocInfo,
        /// 关闭标签 ⌘W.
        CloseTab,
        /// 关闭全部标签.
        CloseAllTabs,
        /// 上一个标签 ⌃⇧⇥.
        PrevTab,
        /// 下一个标签 ⌃⇥.
        NextTab,
        /// 首页（显示首页标签）.
        ShowHome,
        /// 笔记库（pureoffice）.
        OpenNotes,
        /// 窗口/系统动作.
        HideApp,
        HideOthers,
        ShowAll,
        Minimize,
        ZoomWindow,
        ToggleFullScreen,
        CloseWindow,
        About,
        Quit,
        /// 帮助菜单: 欢迎页（首页）.
        ShowWelcome,
        /// 帮助菜单: 键盘快捷键清单.
        ShowShortcuts,
        /// 编辑/格式/视图 menu actions: forwarded to the focused tab's view
        /// through [`DocView::command`] until `writer::*` actions exist.
        Find,
        Replace,
        ClearFormat,
        InsertPageBreak,
        InsertComment,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ZoomPageWidth,
        ToggleNav,
    ]
);

/// The menu bar while an [`OfficeWindow`] is focused (§5 of
/// docs/pureoffice-feature-map.md).
pub fn set_menus(cx: &mut App) {
    use crate::settings::tr;
    cx.set_menus(vec![
        Menu {
            name: APP_NAME.into(),
            items: vec![
                MenuItem::action(tr("关于 PureOffice", "About PureOffice"), About),
                MenuItem::separator(),
                MenuItem::os_submenu(tr("服务", "Services"), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(tr("隐藏 PureOffice", "Hide PureOffice"), HideApp),
                MenuItem::action(tr("隐藏其他", "Hide Others"), HideOthers),
                MenuItem::action(tr("全部显示", "Show All"), ShowAll),
                MenuItem::separator(),
                MenuItem::action(tr("退出 PureOffice", "Quit PureOffice"), Quit),
            ],
        },
        Menu {
            name: tr("文件", "File").into(),
            items: vec![
                MenuItem::action(tr("新建", "New"), NewDoc),
                MenuItem::action(tr("打开…", "Open…"), OpenDoc),
                MenuItem::action(tr("从模板新建…", "New from Template…"), NewFromTemplate),
                MenuItem::separator(),
                MenuItem::action(tr("保存", "Save"), SaveDoc),
                MenuItem::action(tr("另存为…", "Save As…"), SaveDocAs),
                MenuItem::action(tr("导入 DOCX…", "Import DOCX…"), ImportDocx),
                MenuItem::action(tr("输出为 PDF…", "Export as PDF…"), ExportPdf),
                MenuItem::action(tr("打印…", "Print…"), PrintDoc),
                MenuItem::separator(),
                MenuItem::action(tr("文档信息…", "Document Info…"), DocInfo),
                MenuItem::action(tr("关闭标签", "Close Tab"), CloseTab),
                MenuItem::action(tr("关闭窗口", "Close Window"), CloseWindow),
            ],
        },
        Menu {
            name: tr("编辑", "Edit").into(),
            items: {
                use crate::editor::keymap as k;
                vec![
                    MenuItem::os_action(tr("撤销", "Undo"), k::Undo, OsAction::Undo),
                    MenuItem::os_action(tr("重做", "Redo"), k::Redo, OsAction::Redo),
                    MenuItem::separator(),
                    MenuItem::os_action(tr("剪切", "Cut"), k::Cut, OsAction::Cut),
                    MenuItem::os_action(tr("拷贝", "Copy"), k::Copy, OsAction::Copy),
                    MenuItem::os_action(tr("粘贴", "Paste"), k::Paste, OsAction::Paste),
                    MenuItem::action(tr("全选", "Select All"), k::SelectAll),
                    MenuItem::separator(),
                    MenuItem::action(tr("查找…", "Find…"), Find),
                    MenuItem::action(tr("替换…", "Replace…"), Replace),
                ]
            },
        },
        Menu {
            name: tr("格式", "Format").into(),
            items: {
                use crate::editor::keymap as k;
                vec![
                    MenuItem::action(tr("加粗", "Bold"), k::Bold),
                    MenuItem::action(tr("斜体", "Italic"), k::Italic),
                    MenuItem::action(tr("下划线", "Underline"), k::Underline),
                    MenuItem::action(tr("删除线", "Strikethrough"), k::Strike),
                    MenuItem::separator(),
                    MenuItem::action(tr("左对齐", "Align Left"), k::AlignLeft),
                    MenuItem::action(tr("居中", "Align Center"), k::AlignCenter),
                    MenuItem::action(tr("右对齐", "Align Right"), k::AlignRight),
                    MenuItem::separator(),
                    MenuItem::action(tr("清除格式", "Clear Formatting"), ClearFormat),
                ]
            },
        },
        Menu {
            name: tr("视图", "View").into(),
            items: vec![
                MenuItem::action(tr("导航窗格", "Navigation Pane"), ToggleNav),
                MenuItem::separator(),
                MenuItem::action(tr("放大", "Zoom In"), ZoomIn),
                MenuItem::action(tr("缩小", "Zoom Out"), ZoomOut),
                MenuItem::action(tr("实际大小", "Actual Size"), ZoomReset),
                MenuItem::action(tr("页宽", "Page Width"), ZoomPageWidth),
                MenuItem::separator(),
                MenuItem::action(tr("进入 / 退出全屏幕", "Enter / Exit Full Screen"), ToggleFullScreen),
            ],
        },
        Menu {
            name: tr("窗口", "Window").into(),
            items: vec![
                MenuItem::action(tr("最小化", "Minimize"), Minimize),
                MenuItem::action(tr("缩放", "Zoom"), ZoomWindow),
                MenuItem::separator(),
                MenuItem::action(tr("上一个标签", "Previous Tab"), PrevTab),
                MenuItem::action(tr("下一个标签", "Next Tab"), NextTab),
                MenuItem::action(tr("关闭标签", "Close Tab"), CloseTab),
            ],
        },
        Menu {
            name: tr("帮助", "Help").into(),
            items: vec![
                MenuItem::action(tr("欢迎使用 PureOffice", "Welcome to PureOffice"), ShowWelcome),
                MenuItem::action(tr("键盘快捷键", "Keyboard Shortcuts"), ShowShortcuts),
                MenuItem::separator(),
                MenuItem::action(tr("关于 PureOffice", "About PureOffice"), About),
            ],
        },
    ]);
}

/// Whole-window shortcuts. `office::{SaveDoc,…}` need the root view's
/// `key_context("Office")`; editor-context keys stay with the views.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-n", NewDoc, Some("Office")),
        KeyBinding::new("cmd-o", OpenDoc, Some("Office")),
        KeyBinding::new("cmd-s", SaveDoc, Some("Office")),
        KeyBinding::new("cmd-shift-s", SaveDocAs, Some("Office")),
        KeyBinding::new("cmd-shift-p", ExportPdf, Some("Office")),
        KeyBinding::new("cmd-p", PrintDoc, Some("Office")),
        KeyBinding::new("cmd-w", CloseTab, Some("Office")),
        KeyBinding::new("cmd-f", Find, Some("Office")),
        KeyBinding::new("cmd-h", Replace, Some("Office")),
        KeyBinding::new("cmd-=", ZoomIn, Some("Office")),
        KeyBinding::new("cmd--", ZoomOut, Some("Office")),
        KeyBinding::new("cmd-0", ZoomReset, Some("Office")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("Office")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Office")),
    ]);
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &CloseWindow, cx| {
        if let Some(window) = cx.windows().first().copied() {
            // Key dispatch already borrows the window; close after it returns.
            cx.defer(move |cx| {
                let _ = cx.update_window(window, |_, window, _| window.remove_window());
            });
        }
    });
}

/// Paths handed to the app outside a running window (Finder open, second
/// instance): `main.rs` pushes them here, the next `OfficeWindow` drains.
static PENDING_OPEN: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Queue a file path the next `OfficeWindow` opens as a tab.
#[allow(dead_code)]
pub fn push_open(path: PathBuf) {
    PENDING_OPEN.lock().unwrap_or_else(|e| e.into_inner()).push(path);
}

/// What a new document tab opens from.
#[allow(dead_code)]
pub enum DocOpen {
    /// A blank document (新建文字文档 › 空白文档).
    Blank,
    /// One of [`templates()`]; `xml` is the embedded DocxXML when present
    /// (`assets/templates/{id}.xml`, filled by the templates milestone).
    Template { id: &'static str, name: &'static str, xml: Option<&'static [u8]> },
    /// A file on disk (.docx, .md, .txt, .xml — the view decides what it can
    /// actually import).
    File(PathBuf),
    /// A crash/auto backup from [`recovery_dir`].
    Backup(BackupMeta, Vec<u8>),
}

#[allow(dead_code)]
impl DocOpen {
    /// The path this open is bound to, for tab de-duplication and recents.
    pub fn path(&self) -> Option<PathBuf> {
        match self {
            DocOpen::File(p) => Some(p.clone()),
            DocOpen::Backup(m, _) => m.path.clone(),
            _ => None,
        }
    }
}

/// Everything the shell needs from a document view. `writer::WriterView`
/// implements this when it lands; [`StubDoc`] does meanwhile.
pub trait DocView: Render + Focusable + EventEmitter<DocViewEvent> + 'static {
    /// Build the view for this open request.
    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self;
    /// The tab label (文字文稿1, 会议纪要.docx, …).
    fn title(&self, cx: &App) -> SharedString;
    /// The file this tab is bound to (dedup, recents, backup metadata).
    fn path(&self) -> Option<PathBuf>;
    /// Unsaved edits; drives the tab dot and the quit prompt.
    fn dirty(&self, cx: &App) -> bool;
    /// 保存 ⌘S. `as_copy` forces a new file (另存为). The view owns the save
    /// prompt; emit [`DocViewEvent::Saved`] on success.
    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>);
    /// Menu/toolbar commands the shell does not handle itself. Defaults to
    /// a no-op so the stub can ignore the format/view menus.
    fn command(&mut self, _command: DocCommand, _window: &mut Window, _cx: &mut Context<Self>) {}
    /// Window-level chrome this view contributes: the writing Ribbon. The shell
    /// paints it above the document body (one per window, like Word); views
    /// without one return `None`.
    fn ribbon(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
    /// A serialised snapshot for [`recovery_dir`]; `None` means "this view
    /// cannot be backed up" (the tab still works).
    fn backup_snapshot(&self, _cx: &App) -> Option<Vec<u8>> {
        None
    }
    // ---- status bar fields (§6.7) ----
    /// 页码: current page / page count.
    fn page_info(&self, _cx: &App) -> (usize, usize) {
        (1, 1)
    }
    /// 字数.
    fn word_count(&self, _cx: &App) -> usize {
        0
    }
    /// 文档类型 badge (`DOCX` / `DocxXML` / `纯文本`).
    fn kind_label(&self, _cx: &App) -> &'static str {
        "DOCX"
    }
    /// 保存状态 line (`已保存` / `有未保存的修改` / `尚未保存为文件`).
    fn save_state(&self, cx: &App) -> SharedString {
        if self.dirty(cx) {
            crate::settings::tr("有未保存的修改", "Unsaved changes").into()
        } else if self.path().is_none() {
            crate::settings::tr("尚未保存为文件", "Not saved to a file yet").into()
        } else {
            crate::settings::tr("已保存", "Saved").into()
        }
    }
    /// 语言 badge.
    fn language_label(&self, _cx: &App) -> SharedString {
        crate::settings::tr("中文(中国)", "Chinese (China)").into()
    }
    /// 缩放 percentage shown right in the status bar.
    fn zoom_pct(&self, _cx: &App) -> u32 {
        100
    }
}

/// The events a document view emits to the shell.
pub enum DocViewEvent {
    /// Content changed: refresh the tab label/dot and arm the backup timer.
    Changed,
    /// A save completed (clears the dirty dot, drops the pending backup).
    Saved,
}

/// Commands the shell forwards into the focused tab via [`DocView::command`].
/// `writer::WriterView` maps these to its real actions once it exists.
#[derive(Clone, Copy, Debug)]
pub enum DocCommand {
    Find,
    Replace,
    DocInfo,
    ClearFormat,
    InsertPageBreak,
    InsertComment,
    ToggleNav,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ZoomPageWidth,
    Print,
    ExportPdf,
}

/// What the window reports to whoever created it (`main.rs` wiring):
/// 笔记库 opens the upstream `app::Workspace`.
#[derive(Clone)]
pub enum OfficeEvent {
    /// 笔记库（pureoffice）: open/reveal the notes workspace.
    OpenNotes,
}

/// One row of `recent.json`.
#[derive(Clone, Serialize, Deserialize)]
pub struct RecentDoc {
    pub path: PathBuf,
    /// Seconds; `crate::time::civil` renders it.
    pub opened: u64,
}

/// One recoverable backup: `doc-<n>.json` (this) + `doc-<n>.bak` (bytes).
#[derive(Clone, Serialize, Deserialize)]
pub struct BackupMeta {
    /// Stable tab-local id (`doc-3`, `file-7`): backs the .bak file name.
    pub id: String,
    pub title: String,
    /// The original file, when the tab was bound to one.
    pub path: Option<PathBuf>,
    pub saved_at: u64,
}

/// The app-private data directory (`~/Library/Application Support/PureOffice`).
pub fn app_dir() -> PathBuf {
    // `PURE_OFFICE_HOME` keeps tests (and portable installs) out of the real
    // Application Support directory; the reference build has the same switch.
    let dir = match std::env::var_os("PURE_OFFICE_HOME") {
        Some(home) => PathBuf::from(home),
        None => dirs::data_dir().map(|d| d.join(APP_NAME)).unwrap_or_else(|| PathBuf::from(".")),
    };
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// `recovery/`: the 30-second auto-backup index the 文档恢复 pane lists.
pub fn recovery_dir() -> PathBuf {
    let dir = app_dir().join("recovery");
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// Read `recent.json`, most recent first, files that still exist.
pub fn recent_docs() -> Vec<RecentDoc> {
    let Ok(bytes) = std::fs::read(app_dir().join("recent.json")) else {
        return vec![];
    };
    let mut docs: Vec<RecentDoc> = serde_json::from_slice(&bytes).unwrap_or_default();
    docs.retain(|d| d.path.exists());
    docs.sort_by_key(|d| std::cmp::Reverse(d.opened));
    docs
}

/// Prepend `path` to `recent.json` (deduped, capped at 25 entries).
pub fn push_recent(path: &PathBuf) {
    let mut docs = recent_docs();
    docs.retain(|d| &d.path != path);
    docs.insert(0, RecentDoc { path: path.clone(), opened: crate::time::now() });
    docs.truncate(25);
    if let Ok(json) = serde_json::to_vec_pretty(&docs) {
        let _ = std::fs::write(app_dir().join("recent.json"), json);
    }
}

/// All recoverable backups, newest first.
pub fn backups() -> Vec<BackupMeta> {
    let Ok(entries) = std::fs::read_dir(recovery_dir()) else {
        return vec![];
    };
    let mut metas: Vec<BackupMeta> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                return None;
            }
            serde_json::from_slice(&std::fs::read(&p).ok()?).ok()
        })
        .collect();
    metas.sort_by_key(|m| std::cmp::Reverse(m.saved_at));
    metas
}

/// Write (or rewrite) the backup pair for a tab. `bytes` is the view's
/// [`DocView::backup_snapshot`].
fn write_backup(id: &str, title: &str, path: Option<&PathBuf>, bytes: &[u8]) {
    let meta = BackupMeta { id: id.into(), title: title.into(), path: path.cloned(), saved_at: crate::time::now() };
    let dir = recovery_dir();
    if let Ok(json) = serde_json::to_vec_pretty(&meta) {
        let _ = std::fs::write(dir.join(format!("{id}.json")), json);
        let _ = std::fs::write(dir.join(format!("{id}.bak")), bytes);
    }
}

/// Drop a backup pair (restored, or its document was saved).
fn discard_backup(id: &str) {
    let dir = recovery_dir();
    let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
    let _ = std::fs::remove_file(dir.join(format!("{id}.bak")));
}

/// A template tile on the start page. `thumb` picks the skeleton pattern,
/// `xml` is filled in when `assets/templates/` lands (§5 of the plan).
pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// 0 = 空白文档; 1-5 = the skeleton styles the reference build draws.
    pub thumb: u8,
}

/// The six tiles of the reference start page (feature-map §首页).
pub fn templates() -> &'static [Template] {
    static TEMPLATES: &[Template] = &[
        Template { id: "blank", name: "空白文档", desc: "A4 · 宋体五号 · 标准页边距", thumb: 0 },
        Template { id: "report", name: "工作报告", desc: "标题、目录、分章节正文与数据表", thumb: 1 },
        Template { id: "minutes", name: "会议纪要", desc: "会议信息表、议题与决议、待办事项", thumb: 2 },
        Template { id: "gongwen", name: "公文通知", desc: "红头标题、仿宋正文、落款", thumb: 3 },
        Template { id: "resume", name: "个人简历", desc: "基本信息、教育与工作经历", thumb: 4 },
        Template { id: "paper", name: "学术论文", desc: "摘要、关键词、章节与公式", thumb: 5 },
    ];
    TEMPLATES
}

/// The embedded DocxXML for a template, if `assets/templates/{id}.xml` has
/// been built (the templates milestone drops the files in; nothing else
/// changes here).
fn template_xml(id: &str) -> Option<&'static [u8]> {
    let want = format!("templates/{id}.xml");
    crate::assets::FILES.iter().find(|(name, _)| *name == want.as_str()).map(|(_, bytes)| *bytes)
}

/// The tooltip card under a document tab (`office::TabTip` in the binary):
/// title, file path, and the dirty state.
pub struct TabTip {
    pub title: SharedString,
    pub path: Option<PathBuf>,
    pub dirty: bool,
}

impl Render for TabTip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let line = self
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| crate::settings::tr("尚未保存为文件", "Not saved to a file").to_string());
        div()
            .px(px(8.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(12.)).text_color(Theme::text()).child(ui_text(self.title.clone())))
            .child(div().text_size(px(11.)).text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.)).child(ui_text(line)))
            .when(self.dirty, |d| {
                d.child(div().text_size(px(11.)).text_color(c(craft::B500)).child(crate::settings::tr("有未保存的修改", "Unsaved changes")))
            })
    }
}

/// Rich tooltip, as an `AnyView` for `Stateful::tooltip`.
fn tab_tip(title: SharedString, path: Option<PathBuf>, dirty: bool, cx: &mut App) -> AnyView {
    cx.new(|_| TabTip { title, path, dirty }).into()
}

/// One left-nav row of the start page.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeNav {
    Start,
    Recent,
    Templates,
    Recovery,
}

/// A document tab: the view plus a stable id the backup files hang on.
struct Tab<D: DocView> {
    backup_id: String,
    view: Entity<D>,
}

/// A snapshot of the focused tab's status bar fields.
pub struct StatusLine {
    pub page: (usize, usize),
    pub words: usize,
    pub kind: &'static str,
    pub save: SharedString,
    pub language: SharedString,
    pub zoom: u32,
}

/// The office shell window: tab strip + (start page | document) + status bar.
/// `D` is the document view implementing [`DocView`].
pub struct OfficeWindow<D: DocView> {
    focus: FocusHandle,
    /// `None` = 首页.
    active: Option<usize>,
    tabs: Vec<Tab<D>>,
    subs: Vec<Subscription>,
    /// Serialises `DocOpen::Blank`/`Backup` tabs' backup file names.
    serial: usize,
    nav: HomeNav,
    recent: Vec<RecentDoc>,
    backup_list: Vec<BackupMeta>,
    scroll: ScrollHandle,
    /// Debounced 30s auto-backup; dropped+re-armed on every change.
    backup_task: Option<Task<()>>,
    toast: RefCell<Option<(SharedString, Instant)>>,
    /// 退出确认 (§5: 关闭时如存在未保存的更改，弹出保存提示).
    confirm_quit: bool,
    about: bool,
    /// 帮助 › 键盘快捷键 sheet.
    shortcuts: bool,
}

impl<D: DocView> EventEmitter<OfficeEvent> for OfficeWindow<D> {}

impl<D: DocView> OfficeWindow<D> {
    /// A window with the start page and whatever `push_open` queued.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = OfficeWindow {
            focus: cx.focus_handle(),
            active: None,
            tabs: vec![],
            subs: vec![],
            serial: 0,
            nav: HomeNav::Start,
            recent: recent_docs(),
            backup_list: backups(),
            scroll: ScrollHandle::new(),
            backup_task: None,
            toast: RefCell::new(None),
            confirm_quit: false,
            about: false,
            shortcuts: false,
        };
        // The shell must hold keyboard focus itself: the start page has no
        // child that takes it (office-plan, M2a).
        window.focus(&this.focus);
        let pending = std::mem::take(&mut *PENDING_OPEN.lock().unwrap_or_else(|e| e.into_inner()));
        for path in pending {
            this.open_path(path, window, cx);
        }
        this
    }

    // ---------- public API (office-plan wires these into main.rs) ----------

    /// Open a file as a tab (Finder open, 最近使用, 打开…). Existing tabs
    /// for the same path activate instead of duplicating.
    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| t.view.read(cx).path().as_ref() == Some(&path)) {
            return self.switch_tab(ix, window, cx);
        }
        push_recent(&path);
        self.recent = recent_docs();
        self.add_tab(DocOpen::File(path), window, cx);
    }

    /// The 打开… system panel.
    pub fn open_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(crate::settings::text("打开").into()),
            extensions: Some(vec!["docx".into(), "docxxml".into(), "xml".into(), "md".into(), "txt".into()]),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update_in(cx, |w, window, cx| {
                    for p in paths {
                        w.open_path(p, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// A blank document tab (新建文字文档 / ⌘N / the ＋ button).
    pub fn new_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_tab(DocOpen::Blank, window, cx);
    }

    /// 从模板新建 (start page tiles and the file menu).
    pub fn new_from_template(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if id == "blank" {
            return self.new_doc(window, cx);
        }
        let Some(t) = templates().iter().find(|t| t.id == id) else { return };
        self.add_tab(DocOpen::Template { id: t.id, name: t.name, xml: template_xml(t.id) }, window, cx);
    }

    /// Switch the strip's selection to tab `ix` (see [`Self::show_home`] for
    /// the start page).
    pub fn switch_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.active = Some(ix);
        let handle = self.tabs[ix].view.read(cx).focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    /// Select the start page (the 首页 tab).
    pub fn show_home(&mut self, cx: &mut Context<Self>) {
        self.active = None;
        cx.notify();
    }

    /// ⌃⇧⇥ / ⌃⇥: cycle tabs; the start page stays where it is.
    pub fn cycle_tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let n = self.tabs.len();
        let next = match self.active {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if back => 0,
            None => 0,
        };
        self.switch_tab(next, window, cx);
    }

    /// The × / ⌘W on a tab. A dirty tab keeps its recovery backup (§5: unnamed
    /// documents are retained in 文档恢复); a clean one drops it.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        if !self.tabs[ix].view.read(cx).dirty(cx) {
            let id = self.tabs[ix].backup_id.clone();
            discard_backup(&id);
        }
        self.tabs.remove(ix);
        let _ = self.subs.remove(ix);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(i) if i > ix => Some(i - 1),
            Some(i) if i == ix => Some(ix.min(self.tabs.len() - 1)),
            other => other,
        };
        if let Some(i) = self.active {
            let handle = self.tabs[i].view.read(cx).focus_handle(cx);
            window.focus(&handle);
        }
        cx.notify();
    }

    /// 文档恢复 › 恢复: re-open the backup as a tab.
    pub fn restore_backup(&mut self, meta: &BackupMeta, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = std::fs::read(recovery_dir().join(format!("{}.bak", meta.id))).unwrap_or_default();
        if bytes.is_empty() {
            self.show_toast(crate::settings::tr("找不到备份内容", "Backup contents not found").into(), cx);
            return;
        }
        self.add_tab(DocOpen::Backup(meta.clone(), bytes), window, cx);
        discard_backup(&meta.id);
        self.backup_list = backups();
    }

    /// 文档恢复 › 删除.
    pub fn remove_backup(&mut self, meta: &BackupMeta, cx: &mut Context<Self>) {
        discard_backup(&meta.id);
        self.backup_list = backups();
        cx.notify();
    }

    /// ⌘S on the focused tab.
    pub fn save_active(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.active_tab() {
            t.view.update(cx, |d, cx| d.save(as_copy, window, cx));
        }
    }

    /// What the status bar shows for the focused document (§6.7).
    pub fn status(&self, cx: &App) -> Option<StatusLine> {
        let t = self.active.and_then(|i| self.tabs.get(i))?;
        let d = t.view.read(cx);
        Some(StatusLine {
            page: d.page_info(cx),
            words: d.word_count(cx),
            kind: d.kind_label(cx),
            save: d.save_state(cx),
            language: d.language_label(cx),
            zoom: d.zoom_pct(cx),
        })
    }

    /// The window-level toast (import errors, restore failures, …).
    pub fn show_toast(&mut self, text: SharedString, cx: &mut Context<Self>) {
        *self.toast.borrow_mut() = Some((text, Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |w, cx| {
                if w.toast.borrow().as_ref().is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(4)) {
                    *w.toast.borrow_mut() = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---------- internals ----------

    fn active_tab(&self) -> Option<&Tab<D>> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    fn add_tab(&mut self, open: DocOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.serial += 1;
        let view = cx.new(|cx| D::open(&open, window, cx));
        self.subs.push(cx.subscribe_in(&view, window, |this, _view, ev: &DocViewEvent, _window, cx| match ev {
            DocViewEvent::Changed => {
                this.arm_backup(cx);
                cx.notify();
            }
            DocViewEvent::Saved => cx.notify(),
        }));
        let backup_id = match &open {
            DocOpen::Backup(m, _) => format!("backup-{}", m.id),
            DocOpen::File(_) => format!("file-{}", self.serial),
            _ => format!("doc-{}", self.serial),
        };
        self.tabs.push(Tab { backup_id, view });
        self.active = Some(self.tabs.len() - 1);
        let handle = self.tabs[self.tabs.len() - 1].view.read(cx).focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    /// (Re)arm the 30s auto-backup for the focused tab (feature-map §5:
    /// "未命名文档在 文档恢复 中保留").
    fn arm_backup(&mut self, cx: &mut Context<Self>) {
        let secs = std::env::var("PURE_OFFICE_AUTOSAVE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(BACKUP_SECS);
        self.backup_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(secs)).await;
            let _ = this.update(cx, |w, cx| w.write_backup_now(cx));
        }));
    }

    /// Snapshot the focused tab into `recovery/` (called by the timer).
    fn write_backup_now(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.active else { return };
        let Some(t) = self.tabs.get(ix) else { return };
        let d = t.view.read(cx);
        if !d.dirty(cx) {
            return;
        }
        let Some(bytes) = d.backup_snapshot(cx) else { return };
        let title = d.title(cx).to_string();
        let path = d.path();
        write_backup(&t.backup_id, &title, path.as_ref(), &bytes);
    }

    fn command_active(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.active_tab() {
            t.view.update(cx, |d, cx| d.command(command, window, cx));
        }
    }

    /// ⌘W: a document tab closes itself; the start page closes the window.
    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active {
            Some(ix) => self.close_tab(ix, window, cx),
            None => window.remove_window(),
        }
    }

    /// 退出: the save prompt when tabs are dirty, else quit now.
    fn try_quit(&mut self, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|t| t.view.read(cx).dirty(cx)) {
            self.confirm_quit = true;
            cx.notify();
        } else {
            cx.quit();
        }
    }

    fn quit_save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_quit = false;
        for t in &self.tabs {
            t.view.update(cx, |d, cx| d.save(false, window, cx));
        }
        cx.quit();
    }

    fn quit_without_saving(&mut self, cx: &mut Context<Self>) {
        self.confirm_quit = false;
        cx.quit();
    }

    // ---------- rendering ----------

    fn tab_strip(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let on_home = self.active.is_none();
        let mut strip = div().w_full().h(px(34.)).flex().items_center().pl(px(TRAFFIC_GAP)).pr(px(8.)).title_bar().bg(Theme::window());
        // 首页
        strip = strip.child(
            div()
                .id("tab-home")
                .no_drag()
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_t(px(6.))
                .cursor_pointer()
                .when(on_home, |d| d.bg(c(0xffffff)).text_color(Theme::text()))
                .when(!on_home, |d| d.text_color(Theme::sidebar_text()))
                .on_click(cx.listener(|w, _, _, cx| w.show_home(cx)))
                .child(icon("home", 15., Theme::icon()))
                .child(div().text_size(px(13.)).child(ui_text(crate::settings::tr("首页", "Home")))),
        );
        // Document tabs.
        for ix in 0..self.tabs.len() {
            let (title, path, dirty) = {
                let d = self.tabs[ix].view.read(cx);
                (d.title(cx), d.path(), d.dirty(cx))
            };
            let on = self.active == Some(ix);
            let tip_title = title.clone();
            let tip_path = path.clone();
            strip = strip.child(
                div()
                    .id(("tab", ix))
                    .no_drag()
                    .h(px(28.))
                    .max_w(px(220.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_t(px(6.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(c(0xffffff)).shadow_sm().text_color(Theme::text()))
                    .when(!on, |d| d.text_color(Theme::sidebar_text()))
                    .on_click(cx.listener(move |w, _, window, cx| w.switch_tab(ix, window, cx)))
                    .tooltip(move |_window, cx| tab_tip(tip_title.clone(), tip_path.clone(), dirty, cx))
                    .child(svg().path("office-icons/word.svg").size(px(15.)).flex_shrink_0())
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(13.))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(ui_text(title)),
                    )
                    .when(dirty, |d| d.child(div().size(px(6.)).rounded_full().bg(c(craft::B500)).flex_shrink_0()))
                    .child(
                        div()
                            .id(("tab-close", ix))
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(Theme::sidebar_hover()))
                            .on_click(cx.listener(move |w, ev, window, cx| {
                                cx.stop_propagation();
                                let _ = ev;
                                w.close_tab(ix, window, cx);
                            }))
                            .child(icon("x", 12., Theme::icon())),
                    ),
            );
        }
        // ＋
        strip = strip.child(
            div()
                .id("tab-new")
                .no_drag()
                .ml(px(4.))
                .size(px(24.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(Theme::sidebar_hover()))
                .tip(crate::settings::tr("新建文档", "New document"), None)
                .on_click(cx.listener(|w, _, window, cx| w.new_doc(window, cx)))
                .child(icon("plus", 15., Theme::icon())),
        );
        strip.child(div().flex_1()).child(
            div().no_drag().pr(px(8.)).text_size(px(13.)).text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.)).child(APP_NAME),
        )
    }

    fn nav_row(&mut self, which: HomeNav, icon_name: &'static str, office: bool, label: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.nav == which;
        div()
            .id(("nav", which as u8 as usize))
            .h(px(34.))
            .mx(px(10.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(on, |d| d.bg(Theme::sidebar_selected()))
            .when(!on, |d| d.hover(|h| h.bg(Theme::sidebar_hover())))
            .on_click(cx.listener(move |w, _, _, cx| {
                w.nav = which;
                cx.notify();
            }))
            .child(if office {
                svg().path(SharedString::from(format!("office-icons/{icon_name}.svg"))).size(px(16.)).text_color(Theme::icon()).into_any_element()
            } else {
                icon(icon_name, 16., Theme::icon()).into_any_element()
            })
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(if on { c(craft::B500) } else { Theme::sidebar_text() })
                    .child(ui_text(label)),
            )
    }

    fn home_pane(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().w(px(NAV_W)).h_full().flex_shrink_0().flex().flex_col().pt(px(12.)).gap(px(2.)).bg(Theme::window());
        // 新建文字文档
        nav = nav.child(
            div()
                .id("home-new-doc")
                .h(px(38.))
                .mx(px(10.))
                .mb(px(10.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .bg(c(craft::B500))
                .hover(|d| d.bg(c(0x2f6fe4)))
                .on_click(cx.listener(|w, _, window, cx| w.new_doc(window, cx)))
                .child(svg().path("office-icons/file-plus.svg").size(px(16.)).text_color(c(0xffffff)))
                .child(div().text_size(px(14.)).text_color(c(0xffffff)).child(crate::settings::tr("新建文字文档", "New text document"))),
        );
        nav = nav.child(
            div()
                .id("home-open")
                .h(px(34.))
                .mx(px(10.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(Theme::sidebar_hover()))
                .on_click(cx.listener(|w, _, window, cx| w.open_dialog(window, cx)))
                .child(svg().path("office-icons/folder-open.svg").size(px(16.)).text_color(Theme::icon()))
                .child(div().text_size(px(13.)).text_color(Theme::sidebar_text()).child(crate::settings::tr("打开", "Open"))),
        );
        nav = nav
            .child(self.nav_row(HomeNav::Start, "home", false, crate::settings::tr("开始", "Start"), cx))
            .child(self.nav_row(HomeNav::Recent, "recent", true, crate::settings::tr("最近使用", "Recent"), cx))
            .child(self.nav_row(HomeNav::Templates, "template", true, crate::settings::tr("模板", "Templates"), cx))
            .child(self.nav_row(HomeNav::Recovery, "recent", true, crate::settings::tr("文档恢复", "Document recovery"), cx));
        // 笔记库（pureoffice） pinned to the bottom.
        nav = nav.child(div().flex_1()).child(
            div()
                .id("home-notes")
                .h(px(40.))
                .mx(px(10.))
                .mb(px(10.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(Theme::sidebar_hover()))
                .on_click(cx.listener(|_w, _, _, cx| {
                    cx.emit(OfficeEvent::OpenNotes);
                }))
                .child(svg().path("editor-icons/library.svg").size(px(16.)).text_color(Theme::icon()))
                .child(div().text_size(px(13.)).text_color(Theme::sidebar_text()).child("笔记库（pureoffice）")),
        );

        let content = div()
            .id("home-content")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(c(0xffffff))
            .px(px(48.))
            .py(px(36.))
            .flex()
            .flex_col()
            .child(match self.nav {
                HomeNav::Start => self.home_start(cx).into_any_element(),
                HomeNav::Recent => self.home_recent(cx).into_any_element(),
                HomeNav::Templates => self.home_templates(cx).into_any_element(),
                HomeNav::Recovery => self.home_recovery(cx).into_any_element(),
            });
        div().flex_1().min_h_0().w_full().flex().child(nav).child(content)
    }

    fn section(zh: &'static str, en: &'static str) -> Div {
        div()
            .text_size(px(18.))
            .line_height(px(26.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(Theme::text())
            .pb(px(16.))
            .child(crate::settings::tr(zh, en))
    }

    fn tile(t: &'static Template, cx: &mut Context<Self>, prefix: &'static str) -> impl IntoElement {
        let id = t.id;
        div()
            .id((prefix, t.thumb as usize))
            .w(px(170.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(move |w, _, window, cx| w.new_from_template(id, window, cx)))
            .child(
                div()
                    .w(px(170.))
                    .h(px(210.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(crate::ui::list_line())
                    .bg(c(0xffffff))
                    .overflow_hidden()
                    .hover(|d| d.border_color(c(craft::B500)))
                    .child(template_thumb(t.thumb)),
            )
            .child(div().text_size(px(14.)).text_color(Theme::text()).child(ui_text(t.name)))
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.))
                    .child(ui_text(t.desc)),
            )
    }

    fn home_start(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut grid = div().flex().flex_row().flex_wrap().gap(px(28.));
        for t in templates() {
            grid = grid.child(Self::tile(t, cx, "tpl"));
        }
        div()
            .flex()
            .flex_col()
            .child(Self::section("新建", "New"))
            .child(grid)
            .child(div().pt(px(36.)).child(Self::section("最近使用", "Recent")))
            .child(self.recent_list(cx))
    }

    fn home_templates(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        // The same tile grid, without the 空白文档 tile.
        let mut grid = div().flex().flex_row().flex_wrap().gap(px(28.));
        for t in templates().iter().filter(|t| t.thumb != 0) {
            grid = grid.child(Self::tile(t, cx, "tplb"));
        }
        div().flex().flex_col().child(Self::section("模板", "Templates")).child(grid)
    }

    fn recent_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.recent.is_empty() {
            return div()
                .pt(px(4.))
                .text_size(px(13.))
                .text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.))
                .child(crate::settings::tr("还没有最近使用的文档。打开或保存文档后会显示在这里。", "No recent documents yet. Documents you open or save show up here."));
        }
        let mut list = div().flex().flex_col();
        for doc in self.recent.iter().take(20) {
            let path = doc.path.clone();
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            let dir = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            let when = fmt_time(doc.opened);
            list = list.child(
                div()
                    .id(("recent", doc.opened as usize))
                    .h(px(52.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|d| d.bg(Theme::sidebar_hover()))
                    .on_click(cx.listener(move |w, _, window, cx| w.open_path(path.clone(), window, cx)))
                    .child(svg().path("office-icons/word.svg").size(px(26.)).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).text_color(Theme::text()).child(ui_text(name)))
                            .child(div().text_size(px(11.)).text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.)).child(ui_text(dir))),
                    )
                    .child(div().text_size(px(11.)).text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.)).child(ui_text(when))),
            );
        }
        list
    }

    fn home_recent(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_col().child(Self::section("最近使用", "Recent")).child(self.recent_list(cx))
    }

    fn home_recovery(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().flex().flex_col().child(Self::section("文档恢复", "Document recovery"));
        if self.backup_list.is_empty() {
            return page.child(
                div()
                    .pt(px(4.))
                    .text_size(px(13.))
                    .text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.))
                    .child(crate::settings::tr("没有可恢复的文档。", "No documents to recover.")),
            );
        }
        let mut list = div().flex().flex_col().gap(px(10.));
        for meta in self.backup_list.clone() {
            let restore = meta.clone();
            let remove = meta.clone();
            let where_ = meta
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| crate::settings::tr("未命名文档", "Unnamed document").to_string());
            list = list.child(
                div()
                    .h(px(56.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(crate::ui::list_line())
                    .child(svg().path("office-icons/word.svg").size(px(26.)).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).text_color(Theme::text()).child(ui_text(meta.title.clone())))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.))
                                    .child(ui_text(format!("{where_} · {}", fmt_time(meta.saved_at)))),
                            ),
                    )
                    .child(
                        div()
                            .id(("restore", meta.saved_at as usize))
                            .h(px(28.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .bg(c(craft::B500))
                            .text_color(c(0xffffff))
                            .text_size(px(12.))
                            .on_click(cx.listener(move |w, _, window, cx| w.restore_backup(&restore, window, cx)))
                            .child(crate::settings::tr("恢复", "Restore")),
                    )
                    .child(
                        div()
                            .id(("remove-backup", meta.saved_at as usize))
                            .h(px(28.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .border_1()
                            .border_color(crate::ui::list_line())
                            .text_color(Theme::sidebar_text())
                            .text_size(px(12.))
                            .on_click(cx.listener(move |w, _, _, cx| w.remove_backup(&remove, cx)))
                            .child(crate::settings::tr("删除", "Delete")),
                    ),
            );
        }
        page.child(list)
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let st = self.status(cx)?;
        Some(
            div()
                .w_full()
                .h(px(26.))
                .flex()
                .items_center()
                .px(px(12.))
                .gap(px(14.))
                .border_t_1()
                .border_color(crate::ui::list_line())
                .bg(c(0xffffff))
                .text_size(px(11.))
                .text_color(Theme::sidebar_text())
                .child(ui_text(format!("页码: {}/{}", st.page.0, st.page.1)))
                .child(ui_text(format!("字数: {}", st.words)))
                .child(ui_text(st.kind))
                .child(ui_text(st.save))
                .child(ui_text(st.language))
                .child(div().flex_1())
                .child(
                    div()
                        .id("st-nav")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .tip(crate::settings::tr("导航窗格", "Navigation pane"), None)
                        .hover(|d| d.bg(Theme::sidebar_hover()))
                        .on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ToggleNav, window, cx)))
                        .child(icon("panel-left-open", 14., Theme::icon())),
                )
                .child(
                    div()
                        .id("st-page-width")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .tip(crate::settings::tr("页宽", "Page width"), None)
                        .hover(|d| d.bg(Theme::sidebar_hover()))
                        .on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomPageWidth, window, cx)))
                        .child(icon("page-width", 14., Theme::icon())),
                )
                .child(
                    div()
                        .id("st-out")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .tip(crate::settings::tr("缩小", "Zoom out"), None)
                        .hover(|d| d.bg(Theme::sidebar_hover()))
                        .on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomOut, window, cx)))
                        .child(icon("minus", 14., Theme::icon())),
                )
                .child(
                    div()
                        .id("st-in")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .tip(crate::settings::tr("放大", "Zoom in"), None)
                        .hover(|d| d.bg(Theme::sidebar_hover()))
                        .on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomIn, window, cx)))
                        .child(icon("plus", 14., Theme::icon())),
                )
                .child(ui_text(format!("{}%", st.zoom))),
        )
    }

    /// The centered cards: About, 键盘快捷键 and the 退出保存确认 (§5).
    fn overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.about {
            return Some(mask(self.about_card(cx)));
        }
        if self.shortcuts {
            return Some(mask(self.shortcuts_card(cx)));
        }
        if self.confirm_quit {
            let dirty: Vec<String> = self
                .tabs
                .iter()
                .filter(|t| t.view.read(cx).dirty(cx))
                .map(|t| t.view.read(cx).title(cx).to_string())
                .collect();
            let message = if dirty.len() == 1 {
                crate::localized_format!("是否保存对“{}”的更改？", "Do you want to save changes to “{}”?", dirty[0].clone())
            } else {
                crate::localized_format!("是否保存对 {} 个文档的更改？", "Do you want to save changes to {} documents?", dirty.len())
            };
            return Some(mask(self.confirm_card(message, cx)));
        }
        None
    }

    /// The small × used at the top-right of the About / 快捷键 cards.
    fn card_close(id: &'static str, cx: &mut Context<Self>, close: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .bg(theme::rgbaf(0x00, 0x00, 0x00, 0.06))
            .hover(|d| d.bg(theme::rgbaf(0x00, 0x00, 0x00, 0.12)))
            .on_click(cx.listener(move |w, _, _, cx| {
                close(w, cx);
                cx.notify();
            }))
            .child(icon("search-clear", 10., Theme::text_caption()))
    }

    /// The blue "关闭" pinned to a card's bottom-right corner (dlg-about).
    fn card_dismiss(id: &'static str, cx: &mut Context<Self>, close: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(32.))
            .px(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .bg(c(craft::B500))
            .text_color(c(0xffffff))
            .text_size(px(13.))
            .on_click(cx.listener(move |w, _, _, cx| {
                close(w, cx);
                cx.notify();
            }))
            .child(crate::settings::tr("关闭", "Close"))
    }

    /// dlg-about.png: title bar + icon/name/version row + one-line description,
    /// MIT license line, blue 关闭 bottom-right.
    fn about_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(400.))
            .rounded(px(14.))
            .bg(c(0xffffff))
            .shadow_lg()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .pl(px(24.))
                    .pr(px(14.))
                    .pt(px(18.))
                    .pb(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(crate::ui::list_line())
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(Theme::text()).child(crate::settings::tr("关于 PureOffice", "About PureOffice")))
                    .child(Self::card_close("about-x", cx, |w, _| w.about = false)),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .px(px(24.))
                    .pt(px(20.))
                    .child(img(about_icon()).size(px(64.)).flex_shrink_0())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(Theme::text()).child(APP_NAME))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.))
                                    .child(crate::localized_format!("文字文稿 · 版本 {}", "Word · Version {}", env!("CARGO_PKG_VERSION"))),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(24.))
                    .pt(px(14.))
                    .pb(px(4.))
                    .text_size(px(13.))
                    .text_color(Theme::text())
                    .child(crate::settings::tr("基于 pureoffice 编辑器内核的办公文档套件。", "An office document suite built on the pureoffice editor core.")),
            )
            .child(
                div()
                    .px(px(24.))
                    .pt(px(6.))
                    .text_size(px(11.))
                    .text_color(theme::rgbaf(0x99, 0x99, 0x99, 1.))
                    .child("MIT License"),
            )
            .child(
                div()
                    .w_full()
                    .px(px(24.))
                    .pb(px(18.))
                    .flex()
                    .justify_end()
                    .child(Self::card_dismiss("about-close", cx, |w, _| w.about = false)),
            )
    }

    /// 帮助 › 键盘快捷键: the same card shape as About, rows grouped 编辑/格式/视图/窗口.
    fn shortcuts_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let caption = theme::rgbaf(0x99, 0x99, 0x99, 1.);
        let mut rows = div().flex().flex_col().gap(px(2.)).pb(px(8.));
        for (group, entries) in SHORTCUT_GROUPS {
            rows = rows.child(Self::section(group, ""));
            for (keys, zh, en) in *entries {
                rows = rows.child(
                    div()
                        .px(px(24.))
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .child(div().w(px(120.)).flex_shrink_0().text_size(px(12.)).text_color(caption).child(*keys))
                        .child(div().text_size(px(13.)).text_color(Theme::text()).child(crate::settings::tr(zh, en))),
                );
            }
        }
        div()
            .w(px(440.))
            .rounded(px(14.))
            .bg(c(0xffffff))
            .shadow_lg()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .pl(px(24.))
                    .pr(px(14.))
                    .pt(px(18.))
                    .pb(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(crate::ui::list_line())
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(Theme::text()).child(crate::settings::tr("键盘快捷键", "Keyboard Shortcuts")))
                    .child(Self::card_close("shortcuts-x", cx, |w, _| w.shortcuts = false)),
            )
            .child(div().max_h(px(460.)).id("shortcuts-scroll").overflow_y_scroll().pt(px(8.)).child(rows))
    }

    fn confirm_card(&self, message: String, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(360.))
            .rounded(px(12.))
            .bg(c(0xffffff))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(20.))
            .child(div().text_size(px(14.)).text_color(Theme::text()).child(ui_text(message)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(ghost_btn("quit-cancel", crate::settings::tr("取消", "Cancel"), cx.listener(|w, _, _, cx| {
                        w.confirm_quit = false;
                        cx.notify();
                    })))
                    .child(ghost_btn("quit-discard", crate::settings::tr("不保存", "Don't Save"), cx.listener(|w, _, _, cx| w.quit_without_saving(cx))))
                    .child(
                        div()
                            .id("quit-save")
                            .h(px(28.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .bg(c(craft::B500))
                            .text_color(c(0xffffff))
                            .text_size(px(12.))
                            .on_click(cx.listener(|w, _, window, cx| w.quit_save_all(window, cx)))
                            .child(crate::settings::tr("全部保存", "Save All")),
                    ),
            )
    }
}

/// `HH:MM` `YYYY-MM-DD` via the core civil clock.
fn fmt_time(secs: u64) -> String {
    let (y, m, d, h, mi) = crate::time::civil(secs);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}")
}

/// The About card's app icon (same resample as settings.rs's about_icon:
/// pre-shrink to 128px so bilinear sampling stays sharp at 64pt).
fn about_icon() -> ImageSource {
    const PATH: &str = "branding/app-icon.png";
    static ICON: std::sync::LazyLock<Option<Arc<RenderImage>>> = std::sync::LazyLock::new(|| {
        let bytes = crate::assets::Assets.load(PATH).ok()??;
        let mut buf = image::imageops::resize(&image::load_from_memory(&bytes).ok()?.into_rgba8(), 128, 128, image::imageops::FilterType::Lanczos3);
        for px in buf.pixels_mut() {
            px.0.swap(0, 2);
        }
        Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
    });
    match &*ICON { Some(icon) => icon.clone().into(), None => PATH.into() }
}

/// 帮助 › 键盘快捷键: (group label, [(key caption, zh, en)]).
const SHORTCUT_GROUPS: &[(&str, &[(&str, &str, &str)])] = &[
    (
        "文件",
        &[
            ("⌘N", "新建", "New"),
            ("⌘O", "打开", "Open"),
            ("⌘S", "保存", "Save"),
            ("⇧⌘S", "另存为", "Save As"),
            ("⌘P", "打印", "Print"),
            ("⇧⌘P", "输出为 PDF", "Export as PDF"),
            ("⌘W", "关闭标签", "Close Tab"),
        ],
    ),
    (
        "编辑",
        &[
            ("⌘Z", "撤销", "Undo"),
            ("⇧⌘Z", "重做", "Redo"),
            ("⌘X", "剪切", "Cut"),
            ("⌘C", "拷贝", "Copy"),
            ("⌘V", "粘贴", "Paste"),
            ("⇧⌘V", "纯文本粘贴", "Paste Plain"),
            ("⌘A", "全选", "Select All"),
            ("⌘F", "查找", "Find"),
            ("⌘H", "替换", "Replace"),
        ],
    ),
    (
        "格式",
        &[
            ("⌘B", "加粗", "Bold"),
            ("⌘I", "斜体", "Italic"),
            ("⌘U", "下划线", "Underline"),
            ("⇧⌘X", "删除线", "Strikethrough"),
            ("⌘K", "插入链接", "Insert Link"),
            ("⇧⌘L", "左对齐", "Align Left"),
            ("⇧⌘E", "居中", "Align Center"),
            ("⇧⌘R", "右对齐", "Align Right"),
        ],
    ),
    (
        "视图",
        &[
            ("⌘=", "放大", "Zoom In"),
            ("⌘-", "缩小", "Zoom Out"),
            ("⌘0", "实际大小", "Actual Size"),
        ],
    ),
    (
        "窗口",
        &[
            ("⌃⇥", "下一个标签", "Next Tab"),
            ("⌃⇧⇥", "上一个标签", "Previous Tab"),
        ],
    ),
];

/// The dim mask behind a centered card (same shape as transfer.rs's mask).
fn mask(dialog: impl IntoElement) -> AnyElement {
    deferred(div().absolute().inset_0().flex().items_center().justify_center().bg(crate::ui::scrim()).child(dialog)).into_any_element()
}

fn ghost_btn(
    id: &'static str,
    label: &'static str,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(14.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .cursor_pointer()
        .border_1()
        .border_color(crate::ui::list_line())
        .text_color(Theme::sidebar_text())
        .text_size(px(12.))
        .on_click(on)
        .child(label)
}

/// The paper-skeleton thumbnails the reference start page draws. `kind`
/// 1-5 pick the accent bars (公文通知's 红头 is `R500`).
fn template_thumb(kind: u8) -> impl IntoElement {
    let ink = c(0x3a3a3a);
    let line = c(0xd9d9d9);
    let blue = c(craft::B500);
    let red = c(craft::R500);
    let bar = |w: f32, h: f32, color: Hsla| div().w(px(w)).h(px(h)).rounded(px(h / 2.)).bg(color);
    let body = |rows: usize| {
        let mut d = div().flex().flex_col().gap(px(7.)).flex_1();
        for i in 0..rows {
            d = d.child(bar(if i % 4 == 2 { 76. } else { 108. }, 4., line));
        }
        d
    };
    let mut card = div().size_full().flex().flex_col().p(px(16.)).gap(px(8.));
    card = match kind {
        3 => card // 公文通知：红头
            .child(bar(96., 10., red))
            .child(div().flex().justify_center().child(bar(56., 4., line)))
            .child(div().w_full().h(px(1.)).bg(red))
            .child(bar(88., 8., ink))
            .child(body(6)),
        1 => card // 工作报告：标题 + 蓝色小节条 + 表格线
            .child(div().flex().justify_center().child(bar(104., 10., ink)))
            .child(div().flex().justify_center().child(bar(64., 4., line)))
            .child(bar(52., 6., blue))
            .child(body(3))
            .child(div().w_full().h(px(30.)).border_1().border_color(line))
            .child(body(3)),
        2 => card // 会议纪要：信息表 + 蓝色议题条
            .child(div().flex().justify_center().child(bar(72., 10., ink)))
            .child(div().w_full().h(px(34.)).border_1().border_color(line))
            .child(bar(44., 6., blue))
            .child(body(5)),
        4 => card // 个人简历：姓名 + 蓝条 + 表格框
            .child(bar(60., 9., ink))
            .child(bar(36., 5., blue))
            .child(div().w_full().h(px(48.)).border_1().border_color(line))
            .child(bar(40., 6., blue))
            .child(body(4)),
        5 => card // 学术论文：标题居中 + 摘要段
            .child(div().flex().justify_center().child(bar(112., 10., ink)))
            .child(div().flex().justify_center().child(bar(72., 4., line)))
            .child(body(4))
            .child(bar(48., 6., blue))
            .child(body(4)),
        _ => card, // 空白文档
    };
    card
}

impl<D: DocView> Focusable for OfficeWindow<D> {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<D: DocView> Render for OfficeWindow<D> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // PureOffice is a light-mode product: the shell and the start page
        // keep their paper look whatever the app appearance is set to.
        crate::theme::light(|| self.render_window(window, cx))
    }
}

impl<D: DocView> OfficeWindow<D> {
    fn render_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Expire the toast mid-frame cheaply (the timer task also clears it).
        if self.toast.borrow().as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(4)) {
            *self.toast.borrow_mut() = None;
        }
        let body: AnyElement = match self.active {
            Some(ix) => self.tabs.get(ix).map(|t| t.view.clone().into_any_element()).unwrap_or_else(|| div().into_any_element()),
            None => self.home_pane(window, cx).into_any_element(),
        };
        // The Ribbon belongs to the window (M3/D1): the active tab supplies it.
        let ribbon: Option<AnyElement> = match self.active {
            Some(ix) => self
                .tabs
                .get(ix)
                .map(|t| t.view.clone())
                .and_then(|view| view.update(cx, |v, cx| v.ribbon(window, cx))),
            None => None,
        };
        let toast = self.toast.borrow().as_ref().map(|(text, _)| {
            deferred(
                div()
                    .absolute()
                    .bottom(px(48.))
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(c(0x333333))
                            .text_color(c(0xffffff))
                            .text_size(px(12.))
                            .shadow_lg()
                            .child(ui_text(text.clone())),
                    ),
            )
            .into_any_element()
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context("Office")
            .on_action(cx.listener(|w, _: &NewDoc, window, cx| w.new_doc(window, cx)))
            .on_action(cx.listener(|w, _: &OpenDoc, window, cx| w.open_dialog(window, cx)))
            .on_action(cx.listener(|w, _: &OpenFile, window, cx| w.open_dialog(window, cx)))
            .on_action(cx.listener(|w, _: &NewFromTemplate, _, cx| {
                w.active = None;
                w.nav = HomeNav::Templates;
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &SaveDoc, window, cx| w.save_active(false, window, cx)))
            .on_action(cx.listener(|w, _: &SaveDocAs, window, cx| w.save_active(true, window, cx)))
            .on_action(cx.listener(|_w, _: &ImportDocx, window, cx| {
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(crate::settings::text("导入 DOCX").into()),
                    extensions: Some(vec!["docx".into()]),
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = rx.await
                        && let Some(p) = paths.into_iter().next()
                    {
                        this.update_in(cx, |w, window, cx| w.open_path(p, window, cx)).ok();
                    }
                })
                .detach();
            }))
            .on_action(cx.listener(|w, _: &ExportPdf, window, cx| w.command_active(DocCommand::ExportPdf, window, cx)))
            .on_action(cx.listener(|w, _: &PrintDoc, window, cx| w.command_active(DocCommand::Print, window, cx)))
            .on_action(cx.listener(|w, _: &DocInfo, window, cx| w.command_active(DocCommand::DocInfo, window, cx)))
            .on_action(cx.listener(|w, _: &CloseTab, window, cx| w.close_active(window, cx)))
            .on_action(cx.listener(|w, _: &CloseAllTabs, window, cx| {
                while !w.tabs.is_empty() {
                    w.close_tab(0, window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &PrevTab, window, cx| w.cycle_tab(true, window, cx)))
            .on_action(cx.listener(|w, _: &NextTab, window, cx| w.cycle_tab(false, window, cx)))
            .on_action(cx.listener(|w, _: &ShowHome, _, cx| w.show_home(cx)))
            .on_action(cx.listener(|_w, _: &OpenNotes, _, cx| {
                cx.emit(OfficeEvent::OpenNotes);
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|w, _: &About, _, cx| {
                w.about = true;
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ShowWelcome, _, cx| w.show_home(cx)))
            .on_action(cx.listener(|w, _: &ShowShortcuts, _, cx| {
                w.shortcuts = true;
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &Quit, _, cx| w.try_quit(cx)))
            .on_action(cx.listener(|w, _: &Find, window, cx| w.command_active(DocCommand::Find, window, cx)))
            .on_action(cx.listener(|w, _: &Replace, window, cx| w.command_active(DocCommand::Replace, window, cx)))
            .on_action(cx.listener(|w, _: &ClearFormat, window, cx| w.command_active(DocCommand::ClearFormat, window, cx)))
            .on_action(cx.listener(|w, _: &InsertPageBreak, window, cx| w.command_active(DocCommand::InsertPageBreak, window, cx)))
            .on_action(cx.listener(|w, _: &InsertComment, window, cx| w.command_active(DocCommand::InsertComment, window, cx)))
            .on_action(cx.listener(|w, _: &ZoomIn, window, cx| w.command_active(DocCommand::ZoomIn, window, cx)))
            .on_action(cx.listener(|w, _: &ZoomOut, window, cx| w.command_active(DocCommand::ZoomOut, window, cx)))
            .on_action(cx.listener(|w, _: &ZoomReset, window, cx| w.command_active(DocCommand::ZoomReset, window, cx)))
            .on_action(cx.listener(|w, _: &ZoomPageWidth, window, cx| w.command_active(DocCommand::ZoomPageWidth, window, cx)))
            .on_action(cx.listener(|w, _: &ToggleNav, window, cx| w.command_active(DocCommand::ToggleNav, window, cx)))
            .child(self.tab_strip(cx))
            .children(ribbon)
            .child(body)
            .children(self.status_bar(cx))
            .children(toast)
            .children(self.overlay(cx))
            .into_any_element()
    }
}
