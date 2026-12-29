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
//! `OfficeWindow`, actions `NewDoc, OpenDoc, OpenFile, SaveDoc,
//! PrevTab, NextTab, CloseTab, ImportDocx, ExportPdf, …`.

mod backup;
mod chrome;
mod focus;
pub(crate) use focus::{restore_editor_focus,restore_editor_focus_if_orphaned};
mod handle;
pub use handle::{Doc, DocHandle};
#[allow(unused_imports)]
pub use handle::open_doc;
mod opening;
mod strip;
#[allow(dead_code)]
mod stub;
#[allow(unused_imports)]
pub use stub::StubDoc;

use crate::theme::{self, Theme, craft, c};
use crate::fluent;
use crate::ui::{TipExt, TitleBarExt, ui_para, ui_text};
use gpui::{prelude::FluentBuilder, *};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

/// Shown in the tab strip's trailing corner and on the About card.
pub const APP_NAME: &str = "PureOffice";
/// 自动备份间隔 (文档恢复). Overridable for tests: `PURE_OFFICE_AUTOSAVE_SECS`.
const BACKUP_SECS: u64 = 30;
const TOAST_DURATION: Duration = Duration::from_secs(4);
const NAV_W: f32 = 208.;
/// The strip reserves space for the macOS traffic lights.
pub(crate) const TRAFFIC_GAP: f32 = if cfg!(target_os = "macos") { 76. } else { 8. };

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
        /// 新建标签 ⌘T.
        NewTab,
        /// 回收站 (设置 is `app::OpenSettings`).
        OpenTrash,
        /// 上一个标签 ⌃⇧⇥.
        PrevTab,
        /// 下一个标签 ⌃⇥.
        NextTab,
        /// 首页（显示首页标签）.
        ShowHome,
        /// 窗口/系统动作.
        HideApp,
        HideOthers,
        ShowAll,
        Minimize,
        ZoomWindow,
        CloseWindow,
        About,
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
                MenuItem::action(tr("设置…", "Settings…"), crate::app::OpenSettings),
                MenuItem::action(tr("回收站", "Trash"), OpenTrash),
                MenuItem::separator(),
                MenuItem::os_submenu(tr("服务", "Services"), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(tr("隐藏 PureOffice", "Hide PureOffice"), HideApp),
                MenuItem::action(tr("隐藏其他", "Hide Others"), HideOthers),
                MenuItem::action(tr("全部显示", "Show All"), ShowAll),
                MenuItem::separator(),
                quit_menu_item(),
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
                MenuItem::action(tr("进入 / 退出全屏幕", "Enter / Exit Full Screen"), crate::app::ToggleFullScreen),
            ],
        },
        Menu {
            name: tr("窗口", "Window").into(),
            items: vec![
                MenuItem::action(tr("最小化", "Minimize"), Minimize),
                MenuItem::action(tr("缩放", "Zoom"), ZoomWindow),
                MenuItem::separator(),
                MenuItem::action(tr("新建标签", "New Tab"), NewTab),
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
        KeyBinding::new("secondary-z", crate::editor::keymap::Undo, Some(SLIDES_HISTORY_KEY_CONTEXT)),
        KeyBinding::new("secondary-shift-z", crate::editor::keymap::Redo, Some(SLIDES_HISTORY_KEY_CONTEXT)),
        KeyBinding::new("secondary-y", crate::editor::keymap::Redo, Some(SLIDES_HISTORY_KEY_CONTEXT)),
        KeyBinding::new("cmd-n", NewDoc, Some("Office")),
        KeyBinding::new("cmd-t", NewTab, Some("Office")),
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
    cx.on_action(|_: &CloseWindow, cx| request_close_active_window(cx));
}

/// Paths handed to the app outside a running window (Finder open, second
/// instance): `main.rs` pushes them here, the next `OfficeWindow` drains.
#[cfg(not(test))]
static PENDING_OPEN: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
// A test's own: the window of another test must not take its file.
#[cfg(test)]
thread_local!(static PENDING_OPEN: std::sync::Mutex<Vec<PathBuf>> = const { std::sync::Mutex::new(Vec::new()) });

fn pending_open<R>(f: impl FnOnce(&mut Vec<PathBuf>) -> R) -> R {
    let f = |list: &std::sync::Mutex<Vec<PathBuf>>| f(&mut list.lock().unwrap_or_else(|e| e.into_inner()));
    #[cfg(not(test))]
    return f(&PENDING_OPEN);
    #[cfg(test)]
    PENDING_OPEN.with(f)
}


/// Queue a file path the next `OfficeWindow` opens as a tab.
pub fn push_open(path: PathBuf) {
    pending_open(|list| list.push(path));
}

/// What a new document tab opens from.
pub enum DocOpen {
    /// A blank document (新建文字文档 › 空白文档).
    Blank,
    /// A blank document of another component (新建表格 / 演示 / Markdown).
    New(pureoffice_opc::Family),
    /// One of [`templates()`]; `xml` is the embedded DocxXML when present
    /// (`assets/templates/{id}.xml`, filled by the templates milestone).
    Template { id: &'static str, name: &'static str, xml: Option<&'static [u8]> },
    /// A file on disk (.docx, .md, .txt, .xml — the view decides what it can
    /// actually import).
    File(PathBuf),
    /// ZIP bytes bounded and classified during shell preparation; consumers reuse the prepared bytes.
    PreparedZip { path: PathBuf, bytes: Arc<Vec<u8>>, kind: pureoffice_opc::FileKind, fingerprint: Option<crate::save_conflict::FileFingerprint> },
    /// A decrypted OOXML file. Its component and source identity were
    /// determined from the bytes read from the encrypted source handle.
    DecryptedFile { path: PathBuf, bytes: Arc<Vec<u8>>, kind: pureoffice_opc::FileKind, family: pureoffice_opc::Family, origin: crate::crypt::FileIdentity, fingerprint: Option<crate::save_conflict::FileFingerprint> },
    /// A crash/auto backup from [`recovery_dir`].
    Backup(BackupMeta, Vec<u8>),
    /// 打印预览: raw PDF bytes rendered by `PdfView` inside the preview
    /// overlay — never backed up, never a file tab.
    Preview { title: String, bytes: Vec<u8> },
}

fn decrypted_family(kind:pureoffice_opc::FileKind)->Result<pureoffice_opc::Family,pureoffice_opc::crypto::CryptoError> {
    use pureoffice_opc::{Family,FileKind::*};
    match kind {
        Docx|Docm|Dotx|Dotm=>Ok(Family::Writer),
        Xlsx|Xlsm|Xltx=>Ok(Family::Sheet),
        Pptx|Pptm|Potx|Ppsx=>Ok(Family::Slides),
        _=>Err(pureoffice_opc::crypto::CryptoError::Unsupported("decrypted content is not a supported OOXML document".into())),
    }
}

impl DocOpen {
    /// Which component opens this: by content for files (the extension only
    /// breaks ties), the writer for everything else.
    pub fn family(&self) -> std::io::Result<pureoffice_opc::Family> {
        use pureoffice_opc::{Family, FileKind};
        Ok(match self {
            DocOpen::File(p) => {
                let (kind,_)=crate::crypt::probe(p)?;
                kind.family().unwrap_or(Family::Writer)
            }
            DocOpen::PreparedZip { kind, .. } => kind.family().unwrap_or(Family::Writer),
            DocOpen::DecryptedFile { family, .. } => *family,
            DocOpen::New(f) => *f,
            DocOpen::Preview { .. } => Family::Pdf,
            DocOpen::Backup(m, _) => if m.kind=="md-recovery" { Family::Markdown } else { FileKind::from_ext(&m.kind).family().unwrap_or(Family::Writer) },
            _ => Family::Writer,
        })
    }

    pub fn prepare(self) -> std::io::Result<(Self,pureoffice_opc::Family)> {
        use pureoffice_opc::Family;
        match self {
            DocOpen::File(path) => {
                let (kind,opened)=crate::crypt::probe(&path)?;
                let family=kind.family().unwrap_or(Family::Writer);
                match opened {
                    Some(opened)=>Ok((DocOpen::PreparedZip {path,bytes:opened.bytes,kind,fingerprint:opened.fingerprint},family)),
                    None=>Ok((DocOpen::File(path),family)),
                }
            }
            open=>{
                let family=open.family()?;
                Ok((open,family))
            }
        }
    }
}

pub(crate) fn read_docopen_file(open: &DocOpen) -> std::io::Result<(PathBuf, crate::crypt::OpenedBytes)> {
    match open {
        DocOpen::File(path) => Ok((path.clone(), crate::crypt::read(path)?)),
        DocOpen::PreparedZip { path, bytes, kind, fingerprint } => Ok((path.clone(),crate::crypt::OpenedBytes {bytes:bytes.clone(),fingerprint:*fingerprint,protected_origin:None,kind:Some(*kind)})),
        DocOpen::DecryptedFile { path, bytes, kind, origin, fingerprint, .. } => Ok((path.clone(), crate::crypt::OpenedBytes { bytes: bytes.clone(), fingerprint:*fingerprint, protected_origin: Some(origin.clone()), kind: Some(*kind) })),
        _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "document source is not a file")),
    }
}

fn valid_backup(kind: &str, title: &str, bytes: &[u8]) -> bool {
    use pureoffice_opc::FileKind as K;
    match kind {
        "writer-recovery"=>pureoffice_core::recovery::read_writer(bytes).is_ok(),
        "md-recovery"=>crate::mdview::read_recovery(bytes).is_ok(),
        "md"=>std::str::from_utf8(bytes).is_ok(),
        "xlsx"|"xlsm"|"xltx"=> {
            let actual=pureoffice_opc::sniff(bytes,kind);
            matches!(actual,K::Xlsx|K::Xlsm|K::Xltx)&&pureoffice_sheet::Workbook::open(bytes,actual,title).is_ok()
        }
        "pptx"|"pptm"|"potx"|"ppsx"=> {
            matches!(pureoffice_opc::sniff(bytes,kind),K::Pptx|K::Pptm|K::Potx|K::Ppsx)&&pureoffice_slides::Presentation::open(bytes).is_ok()
        }
        "pdf"=>pureoffice_pdf::Pdf::open(bytes.to_vec()).is_ok(),
        _=>std::str::from_utf8(bytes).ok().is_some_and(|s|crate::docxml::parse(s).is_ok()),
    }
}

/// Everything the shell needs from a document view. `writer::WriterView`
/// implements this when it lands; [`StubDoc`] does meanwhile.
pub trait DocView: Render + Focusable + EventEmitter<DocViewEvent> + 'static {
    /// The component this view is (tab icon, accent colour, file dialogs).
    const FAMILY: pureoffice_opc::Family;
    /// Build the view for this open request.
    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self;
    /// The tab label (文字文稿1, 会议纪要.docx, …).
    fn title(&self, cx: &App) -> SharedString;
    /// The file this tab is bound to (dedup, recents, backup metadata).
    fn path(&self) -> Option<PathBuf>;
    /// Unsaved edits; drives the tab dot and the quit prompt.
    fn dirty(&self, cx: &App) -> bool;
    fn modal_open(&self, _cx: &App) -> bool { false }
    fn pending_editor_close(&mut self, _window:&mut Window, _cx:&mut Context<Self>) -> bool { false }
    /// Whether this document saves in a format that can carry an open
    /// password (the OOXML family); drives the title bar's lock button.
    fn can_encrypt(&self, _cx: &App) -> bool { false }
    /// Whether an open password is set for the next save.
    fn encrypted(&self, _cx: &App) -> bool { false }
    fn recovery_sensitive(&self, cx: &App) -> bool { self.encrypted(cx) }
    /// Set or clear (None) the open password used by the next save.
    fn set_password(&mut self, _password: Option<String>, _cx: &mut Context<Self>) {}
    /// Its side of saving in the background.
    fn saver(&self) -> Option<&crate::saving::Saver> { None }
    /// 保存 ⌘S. `as_copy` forces a new file (另存为). The view owns the save
    /// prompt; [`DocViewEvent::Saved`] follows once the file is written.
    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>);
    /// Menu/toolbar commands the shell does not handle itself. Defaults to
    /// a no-op so the stub can ignore the format/view menus.
    fn command(&mut self, _command: DocCommand, _window: &mut Window, _cx: &mut Context<Self>) {}
    /// 打印预览: the document as PDF bytes (the same paint ops as PDF export).
    /// `None` when the component cannot preview.
    fn pdf_bytes(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Vec<u8>> {
        None
    }
    /// Window-level chrome this view contributes: the writing Ribbon. The shell
    /// paints it above the document body (one per window, like Word); views
    /// without one return `None`.
    fn ribbon(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
    /// Its size, and what it shows as a number: the window draws it again only
    /// when that changes. `None` without a Ribbon.
    fn ribbon_look(&mut self) -> Option<crate::ribbon::Look> { None }
    /// A copy of the document for [`recovery_dir`], to be serialised on
    /// another thread: only clone here. `None` means "this view cannot be
    /// backed up" (the tab still works).
    fn backup_snapshot(&self, _cx: &App) -> Option<Snapshot> {
        None
    }
    /// The format of [`DocView::backup_snapshot`] (picks the component on
    /// restore).
    fn backup_ext(&self) -> &'static str {
        "xml"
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
    /// The status bar's left-hand fields: 页码/字数 for text, 第 n 张 for
    /// slides, 求和/平均/计数 for a sheet selection.
    fn status_items(&self, cx: &App) -> Vec<SharedString> {
        let (p, n) = self.page_info(cx);
        vec![crate::localized_format!("页码: {}/{}", "Page {}/{}", p, n).into(), crate::localized_format!("字数: {}", "Words: {}", self.word_count(cx)).into()]
    }
    /// 文档类型 badge (`DOCX` / `DocxXML` / `纯文本`).
    fn kind_label(&self, _cx: &App) -> &'static str {
        "DOCX"
    }
    /// 保存状态 line (`正在保存…` / `已保存` / `有未保存的修改` / `尚未保存为文件`).
    fn save_state(&self, cx: &App) -> SharedString {
        if self.saver().is_some_and(|s| s.running()) {
            crate::settings::tr("正在保存…", "Saving…").into()
        } else if self.dirty(cx) {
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
    /// Every Ribbon command, for the title bar's command search.
    fn commands(&self) -> Vec<crate::ribbon::CmdInfo> {
        vec![]
    }
    /// Run a command from [`DocView::commands`].
    fn run_command(&mut self, _id: &str, _window: &mut Window, _cx: &mut Context<Self>) {}
    /// 缩放 percentage shown right in the status bar.
    fn zoom_pct(&self, _cx: &App) -> u32 {
        100
    }
}

/// The events a document view emits to the shell.
pub enum DocViewEvent {
    /// Content changed: refresh the tab label/dot and arm the backup timer.
    Changed,
    /// Effective view zoom changed without editing the document.
    ZoomChanged,
    /// A save completed (clears the dirty dot, drops the pending backup).
    Saved,
    /// The Ribbon's 文件 button: show the Backstage.
    Backstage,
    /// Esc inside a transient view (打印预览): close it. Only `PdfView`
    /// embedded in `PrintPreview` emits this.
    Cancel,
    /// A Ribbon 打印预览 item on the tab: open the overlay over this window.
    PrintPreview,
    /// A view asks for the window toast (rejected PDF merge, …).
    Toast(SharedString),
}

/// Commands the shell forwards into the focused tab via [`DocView::command`].
/// `writer::WriterView` maps these to its real actions once it exists.
#[derive(Clone, Copy, Debug)]
pub enum DocCommand {
    Undo,
    Redo,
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

const SLIDES_HISTORY_KEY_CONTEXT:&str="Office && SlidesHistory";

fn office_key_context(family:Option<pureoffice_opc::Family>)->&'static str {
    if family==Some(pureoffice_opc::Family::Slides) {"Office SlidesHistory"} else {"Office"}
}

fn dispatch_history_shortcut(family:Option<pureoffice_opc::Family>,shell_input_focused:bool,redo:bool,dispatch:impl FnOnce(DocCommand))->bool {
    if shell_input_focused {return false;}
    let command=match (family,redo) {
        (Some(pureoffice_opc::Family::Slides),false)=>DocCommand::Undo,
        (Some(pureoffice_opc::Family::Slides),true)=>DocCommand::Redo,
        _=>return false,
    };
    dispatch(command);
    true
}

/// One row of `recent.json`.
#[derive(Clone, Serialize, Deserialize)]
pub struct RecentDoc {
    pub path: PathBuf,
    /// Seconds; `crate::time::civil` renders it.
    pub opened: u64,
}

pub use pureoffice_core::recovery::BackupMeta;
pub use backup::Snapshot;
use backup::discard as discard_backup;

/// The app-private data directory (`~/Library/Application Support/PureOffice`).
#[cfg(test)]
fn default_app_dir() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        std::env::temp_dir().join(format!("pureoffice-app-test-{}-{stamp}",std::process::id()))
    }).clone()
}

#[cfg(not(test))]
fn default_app_dir() -> PathBuf {
    dirs::data_dir().map(|d| d.join(APP_NAME)).unwrap_or_else(|| PathBuf::from("."))
}

pub fn app_dir() -> PathBuf {
    let dir = match std::env::var_os("PURE_OFFICE_HOME") {
        Some(home) => PathBuf::from(home),
        None => default_app_dir(),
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
    pureoffice_core::recovery::list(&recovery_dir())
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
        Template { id: "notice", name: "公文通知", desc: "红头标题、仿宋正文、落款", thumb: 3 },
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

/// The tooltip under a document tab: title, file path and the dirty state,
/// in the shell's opaque tooltip bubble (`ui::Tooltip`) like every other
/// chrome tip.
fn tab_tip(title: &str, path: Option<&std::path::Path>, dirty: bool) -> String {
    let path = path.map(|p| p.display().to_string()).unwrap_or_else(|| crate::settings::tr("尚未保存为文件", "Not saved to a file").to_string());
    let mut tip = format!("{title}\n{path}");
    if dirty {
        tip.push('\n');
        tip.push_str(crate::settings::tr("有未保存的修改", "Unsaved changes"));
    }
    tip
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
struct Tab {
    backup_id: String,
    view: Doc,
    _sub: Subscription,
}

impl Tab {
    /// The tab has changes a recovery copy may hold (protected ones may not:
    /// the copies are plain files).
    fn wants_backup(&self, cx: &App) -> bool { !self.view.recovery_sensitive(cx) && self.view.dirty(cx) }

    fn backup(&self, cx: &App) -> backup::Copy {
        let d = &self.view;
        backup::Copy::new(&self.backup_id, &d.title(cx), d.path(cx), d.backup_ext(cx), d.backup_snapshot(cx))
    }
}

/// A snapshot of the focused tab's status bar fields.
#[derive(Hash)]
pub struct StatusLine {
    pub items: Vec<SharedString>,
    pub kind: &'static str,
    pub save: SharedString,
    pub language: SharedString,
    pub zoom: u32,
}

#[cfg(test)]
pub(crate) mod status_test_capture {
    use std::cell::RefCell;

    #[derive(Clone,Debug)]
    pub(crate) struct Sample {
        pub seq:u64,
        pub office_id:String,
        pub document_id:String,
        pub items:Vec<String>,
    }

    struct Capture {
        office_id:String,
        document_id:String,
        seq:u64,
        last:Option<Sample>,
    }

    thread_local! { static CAPTURE:RefCell<Option<Capture>>=const { RefCell::new(None) }; }

    pub(crate) struct Guard;

    pub(crate) fn start(office_id:String,document_id:String)->Guard {
        CAPTURE.with(|capture| *capture.borrow_mut()=Some(Capture {office_id,document_id,seq:0,last:None}));
        Guard
    }

    pub(crate) fn record(office_id:String,document_id:String,items:Vec<String>) {
        CAPTURE.with(|capture| {
            let mut capture=capture.borrow_mut();
            let Some(capture)=capture.as_mut() else {return;};
            if capture.office_id!=office_id||capture.document_id!=document_id {return;}
            capture.seq=capture.seq.wrapping_add(1);
            capture.last=Some(Sample {seq:capture.seq,office_id,document_id,items});
        });
    }

    pub(crate) fn last()->Option<Sample> {
        CAPTURE.with(|capture| capture.borrow().as_ref().and_then(|capture| capture.last.clone()))
    }

    impl Drop for Guard {
        fn drop(&mut self) { CAPTURE.with(|capture| *capture.borrow_mut()=None); }
    }
}

/// The office shell window: tab strip + (start page | document) + status bar.
/// `D` is the document view implementing [`DocView`].
/// The password prompt for an encrypted file being opened.
struct Unlock {
    path: PathBuf,
    source: crate::crypt::EncryptedSource,
    request_id: u64,
    cancelled: Arc<AtomicBool>,
    busy: bool,
    field: Entity<crate::input::TextField>,
    error: Option<SharedString>,
    _sub: Subscription,
}

/// 加密: set / change / remove the active document's open password.
struct Protect {
    password: Entity<crate::input::TextField>,
    confirm: Entity<crate::input::TextField>,
    error: Option<SharedString>,
    _subs: [Subscription; 2],
}

pub struct OfficeWindow {
    unlock: Option<Unlock>,
    unlock_generation: u64,
    /// The file being read, and those that open after it.
    opening: Option<opening::Opening>,
    open_queue: VecDeque<PathBuf>,
    protect: Option<Protect>,
    focus: FocusHandle,
    /// `None` = 首页.
    active: Option<usize>,
    tabs: Vec<Tab>,
    _subs: Vec<Subscription>,
    nav: HomeNav,
    recent: Vec<RecentDoc>,
    backup_list: Vec<BackupMeta>,
    scroll: ScrollHandle,
    /// Bounded interval: continuous typing must not postpone recovery.
    backup_task: Option<Task<()>>,
    /// The automatic backup that is being written.
    backup_writing: Option<Task<()>>,
    /// Reading `backup_list` again after it.
    backup_listing: Option<Task<()>>,
    toast: RefCell<Option<(SharedString, Instant)>>,
    toast_hovered: bool,
    toast_generation: u64,
    toast_scroll: ScrollHandle,
    toast_bounds: ScrollHandle,
    /// 退出确认 (§5: 关闭时如存在未保存的更改，弹出保存提示).
    confirm_quit: bool,
    quit_dirty_titles: Vec<String>,
    quit_has_sensitive_changes: bool,
    confirm_window_close: bool,
    confirm_close: Option<String>,
    about: bool,
    /// 帮助 › 键盘快捷键 sheet.
    shortcuts: bool,
    /// The document tabs' strip, and the (active tab, tabs, window width) it was last scrolled for.
    tab_scroll: ScrollHandle,
    tab_shown: (Option<usize>, usize, i32),
    tab_follow: u8,
    strips: strip::Strips,
    /// What the status bar shows in this frame.
    status_line: Option<StatusLine>,
    /// The title bar's ＋ menu is open.
    new_menu: bool,
    /// 文件 → Backstage over the active document.
    backstage: bool,
    /// ⌘P 打印预览 overlay: the active doc rendered as a `PdfView` strip.
    preview: Option<Entity<crate::print_preview::PrintPreview>>,
    /// The title bar's command search (告诉我你想做什么).
    search: Entity<crate::input::TextField>,
    search_ix: usize,
    _search_sub: Subscription,
    #[cfg(test)]
    shell_zoom_samples: RefCell<Vec<(u32,u32,Size<Pixels>,bool)>>,
    #[cfg(test)]
    shell_frame_context: std::cell::Cell<(Size<Pixels>,bool)>,
    #[cfg(test)]
    shell_zoom_budget: std::cell::Cell<Option<usize>>,
    #[cfg(test)]
    shell_zoom_events: std::cell::Cell<usize>,
}


impl OfficeWindow {
    /// A window with the start page and whatever `push_open` queued.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            let mut f = crate::input::TextField::new(("搜索命令", "Search commands"), cx);
            f.size = 12.;
            f.line_height = 18.;
            f
        });
        let search_sub = cx.subscribe_in(&search, window, |w: &mut Self, _, ev: &crate::input::TextFieldEvent, window, cx| w.on_search(*ev, window, cx));
        // The system switched between light and dark (or the app's own look changed).
        let appear_sub = cx.observe_window_appearance(window, |_, _, cx| if crate::settings::sync_dark(cx) { cx.defer(crate::settings::refresh_open); });
        // The next launch opens it at this size.
        cx.observe_window_bounds(window, |_, window, cx| crate::quick_note::remember(window, false, cx)).detach();
        let this_focus = cx.focus_handle();
        // A click on the chrome lands on the shell: the document gets the keyboard back.
        let shell_sub = cx.on_focus(&this_focus, window, |shell, window, cx| shell.restore_document_focus(None, false, window, cx));
        let focus_sub = cx.on_focus_lost(window, |shell, window, cx| shell.restore_document_focus(None, false, window, cx));
        let activation_sub = cx.observe_window_activation(window, |shell, window, cx| {
            if window.is_window_active() { shell.restore_document_focus(None, false, window, cx); }
        });
        let mut this = OfficeWindow {
            focus: this_focus,
            active: None,
            tabs: vec![],
            _subs: vec![appear_sub, shell_sub, focus_sub, activation_sub],
            nav: HomeNav::Start,
            recent: recent_docs(),
            backup_list: backups(),
            scroll: ScrollHandle::new(),
            backup_task: None,
            backup_writing: None,
            backup_listing: None,
            toast: RefCell::new(None),
            toast_hovered: false,
            toast_generation: 0,
            toast_scroll: ScrollHandle::new(),
            toast_bounds: ScrollHandle::new(),
            confirm_quit: false,
            quit_dirty_titles: Vec::new(),
            quit_has_sensitive_changes: false,
            confirm_window_close: false,
            confirm_close: None,
            unlock: None,
            unlock_generation: 0,
            opening: None,
            open_queue: VecDeque::new(),
            protect: None,
            about: false,
            shortcuts: false,
            tab_scroll: ScrollHandle::new(),
            tab_shown: (None, 0, 0),
            tab_follow: 0,
            new_menu: false,
            backstage: false,
            preview: None,
            search,
            search_ix: 0,
            _search_sub: search_sub,
            strips: strip::Strips::new(cx),
            status_line: None,
            #[cfg(test)]
            shell_zoom_samples: RefCell::new(Vec::new()),
            #[cfg(test)]
            shell_frame_context: std::cell::Cell::new((size(px(0.),px(0.)),false)),
            #[cfg(test)]
            shell_zoom_budget: std::cell::Cell::new(None),
            #[cfg(test)]
            shell_zoom_events: std::cell::Cell::new(0),
        };
        // The shell must hold keyboard focus itself: the start page has no
        // child that takes it (office-plan, M2a).
        window.focus(&this.focus);
        let close_guard=cx.weak_entity();
        window.on_window_should_close(cx,move |window,app| {
            close_guard.update(app,|office,cx|office.may_close(window,cx)).unwrap_or(true)
        });
        let pending = pending_open(std::mem::take);
        this.open_paths(pending, window, cx);
        this
    }

    #[cfg(test)]
    pub(crate) fn active_writer_for_test(&self)->Entity<crate::writer::WriterView> {
        let ix=self.active.expect("active Writer tab");
        self.tabs[ix].view.view().downcast::<crate::writer::WriterView>().expect("active tab is Writer")
    }

    // ---------- public API (office-plan wires these into main.rs) ----------

    fn password_field(window: &mut Window, cx: &mut Context<Self>, placeholder: &'static str) -> Entity<crate::input::TextField> {
        let f = cx.new(|cx| {
            let mut f = crate::input::TextField::new(placeholder, cx);
            f.mask = true;
            f
        });
        window.focus(&f.focus_handle(cx));
        f
    }

    fn cancel_unlock_and_continue(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if let Some(u)=self.unlock.take() { u.cancelled.store(true,Ordering::Relaxed); }
        self.unlock_generation=self.unlock_generation.wrapping_add(1);
        self.open_next(window,cx);
        if self.unlock.is_none() {
            if self.active.is_some() { self.restore_document_focus(None,true,window,cx); }
            else { window.focus(&self.focus); }
        }
        cx.notify();
    }

    fn invalidate_unlock_request(&mut self) {
        self.unlock_generation = self.unlock_generation.wrapping_add(1);
        if let Some(u) = &mut self.unlock {
            u.cancelled.store(true, Ordering::Relaxed);
            u.cancelled = Arc::new(AtomicBool::new(false));
            u.request_id = self.unlock_generation;
            u.busy = false;
        }
    }

    fn ask_password(&mut self, path: PathBuf, source: crate::crypt::EncryptedSource, window: &mut Window, cx: &mut Context<Self>) {
        self.unlock_generation=self.unlock_generation.wrapping_add(1);
        let request_id = self.unlock_generation;
        let field = Self::password_field(window, cx, crate::settings::tr("密码", "Password"));
        let sub = cx.subscribe_in(&field, window, |w, _, ev: &crate::input::TextFieldEvent, window, cx| match ev {
            crate::input::TextFieldEvent::Submit => w.unlock_ok(window, cx),
            crate::input::TextFieldEvent::Cancel => w.cancel_unlock_and_continue(window,cx),
            crate::input::TextFieldEvent::Changed => {
                if w.unlock.as_ref().is_some_and(|u| u.busy) {
                    w.invalidate_unlock_request();
                } else if let Some(u) = &mut w.unlock { u.error = None; }
                cx.notify();
            }
            _ => {}
        });
        self.unlock = Some(Unlock { path, source, request_id, cancelled: Arc::new(AtomicBool::new(false)), busy: false, field, error: None, _sub: sub });
        cx.notify();
    }

    fn unlock_ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = &mut self.unlock else { return };
        if u.busy { return; }
        let (path, file) = (u.path.clone(), u.path.clone());
        let password = u.field.read(cx).text.clone();
        let bytes = u.source.bytes.clone();
        let origin = u.source.identity.clone();
        let fingerprint = u.source.fingerprint;
        let cancelled = u.cancelled.clone();
        let request_id = u.request_id;
        u.busy = true;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let plain = pureoffice_opc::crypto::decrypt_cancellable(&bytes, &password, &cancelled)?;
            let kind = pureoffice_opc::sniff(&plain, "");
            let family = decrypted_family(kind)?;
            Ok::<_, pureoffice_opc::crypto::CryptoError>(opening::load(DocOpen::DecryptedFile { path: file, bytes: Arc::new(plain), kind, family, origin, fingerprint }))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |w, window, cx| {
                if w.unlock.as_ref().is_none_or(|u| u.request_id != request_id) { return; }
                match result {
                    Ok(Ok(loaded)) => {
                        w.add_loaded(loaded, window, cx);
                        w.unlock = None;
                        w.note_recent(&path);
                        cx.notify();
                        w.open_next(window,cx);
                    }
                    Ok(Err(e)) => {
                        w.show_toast(e.into(), cx);
                        w.cancel_unlock_and_continue(window,cx);
                    }
                    Err(pureoffice_opc::crypto::CryptoError::Cancelled) => {}
                    Err(e) => {
                        let message = match e {
                            pureoffice_opc::crypto::CryptoError::WrongPassword => crate::settings::tr("密码不正确，请重试", "Wrong password; try again").to_string(),
                            pureoffice_opc::crypto::CryptoError::Unsupported(s) => crate::localized_format!("不支持这种加密方式（{}）", "This encryption isn't supported ({})", s),
                            other => other.to_string(),
                        };
                        if let Some(u) = &mut w.unlock { u.busy = false; u.error = Some(message.into()); }
                        cx.notify();
                    }
                }
            });
        }).detach();
    }

    fn open_protect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = Self::password_field(window, cx, crate::settings::tr("密码", "Password"));
        let confirm = cx.new(|cx| {
            let mut f = crate::input::TextField::new(("再次输入密码", "Re-enter password"), cx);
            f.mask = true;
            f
        });
        let handler = |w: &mut Self, _: &Entity<crate::input::TextField>, ev: &crate::input::TextFieldEvent, window: &mut Window, cx: &mut Context<Self>| match ev {
            crate::input::TextFieldEvent::Submit => w.protect_ok(window, cx),
            crate::input::TextFieldEvent::Cancel => { w.protect = None; cx.notify(); }
            crate::input::TextFieldEvent::Changed => { if let Some(p) = &mut w.protect { p.error = None; } cx.notify(); }
            _ => {}
        };
        let subs = [cx.subscribe_in(&password, window, handler), cx.subscribe_in(&confirm, window, handler)];
        self.protect = Some(Protect { password, confirm, error: None, _subs: subs });
        cx.notify();
    }

    fn protect_ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.protect else { return };
        let (a, b) = (p.password.read(cx).text.clone(), p.confirm.read(cx).text.clone());
        let error = if a.is_empty() {
            Some(crate::settings::tr("请输入密码", "Enter a password"))
        } else if a != b {
            Some(crate::settings::tr("两次输入的密码不一致", "The passwords don't match"))
        } else {
            None
        };
        if let Some(e) = error {
            if let Some(p) = &mut self.protect { p.error = Some(e.into()); }
            cx.notify();
            return;
        }
        self.protect = None;
        if let Some(view) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.view.clone()) {
            view.set_password(Some(a), cx);
            self.show_toast(crate::settings::tr("已设置打开密码，保存后生效", "Password set; it takes effect when you save").into(), cx);
            self.restore_document_focus(Some(view.view().entity_id()), true, window, cx);
        }
        cx.notify();
    }

    fn remove_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.protect = None;
        if let Some(view) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.view.clone()) {
            view.set_password(None, cx);
            self.show_toast(crate::settings::tr("已移除打开密码，保存后生效", "Password removed; it takes effect when you save").into(), cx);
            self.restore_document_focus(Some(view.view().entity_id()), true, window, cx);
        }
        cx.notify();
    }

    fn unlock_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let u = self.unlock.as_ref()?;
        let tr = crate::settings::tr;
        let name = u.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let family = crate::office::chrome::path_family(&u.path);
        Some(
            crate::fd::card("unlock-card")
                .w(px(420.))
                .child(crate::fd::header(tr("输入密码", "Enter password"), cx.listener(|w, _, window, cx| w.cancel_unlock_and_continue(window,cx))))
                .child(
                    crate::fd::body()
                        .child(div().flex().items_center().gap(px(8.)).child(fluent::icon("lock_closed", 16., fluent::text_secondary())).child(div().text_size(px(13.)).child(crate::localized_format!("「{}」受密码保护。", "“{}” is password protected.", name))))
                        .child(crate::fd::field(tr("密码", "Password"), crate::fd::input(&u.field)))
                        .children(u.error.clone().map(crate::fd::error)),
                )
                .child(
                    crate::fd::footer()
                        .child(crate::fd::secondary("unlock-cancel", tr("取消", "Cancel")).on_click(cx.listener(|w, _, window, cx| w.cancel_unlock_and_continue(window,cx))))
                        .child(if u.busy {
                            div().id("unlock-ok").h(px(32.)).min_w(px(88.)).px(px(14.)).flex().items_center().justify_center().rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface()).text_size(px(13.)).text_color(fluent::text_secondary()).child(tr("正在打开…", "Opening…")).into_any_element()
                        } else {
                            crate::fd::primary("unlock-ok", tr("打开", "Open"), family).on_click(cx.listener(|w, _, window, cx| w.unlock_ok(window, cx))).into_any_element()
                        }),
                )
                .into_any_element(),
        )
    }

    fn protect_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.protect.as_ref()?;
        let tr = crate::settings::tr;
        let tab = self.active.and_then(|i| self.tabs.get(i));
        let family = tab.map(|t| t.view.family()).unwrap_or(pureoffice_opc::Family::Writer);
        let on = tab.is_some_and(|t| t.view.encrypted(cx));
        Some(
            crate::fd::card("protect-card")
                .w(px(440.))
                .child(crate::fd::header(if on { tr("修改打开密码", "Change password") } else { tr("用密码加密", "Encrypt with password") }, cx.listener(|w, _, _, cx| { w.protect = None; cx.notify(); })))
                .child(
                    crate::fd::body()
                        .child(crate::fd::hint(tr("打开此文档时需要输入密码。密码一旦遗忘无法找回，请妥善保管。", "The password is required to open this document. A forgotten password can't be recovered, so keep it safe.")))
                        .child(crate::fd::field(tr("密码", "Password"), crate::fd::input(&p.password)))
                        .child(crate::fd::field(tr("确认密码", "Confirm password"), crate::fd::input(&p.confirm)))
                        .child(crate::fd::hint(tr("新设置的密码在下次保存时生效，加密使用 AES-256。未设置密码时，加密来源必须另存为未加密副本；敏感内容不会自动恢复。", "The password takes effect at the next save and uses AES-256. Without a password, encrypted sources must be saved as a separate unencrypted copy; sensitive content is not automatically recovered.")))
                        .children(p.error.clone().map(crate::fd::error)),
                )
                .child(
                    crate::fd::footer()
                        .when(on, |f| f.child(crate::fd::secondary("protect-remove", tr("移除密码", "Remove password")).on_click(cx.listener(|w, _, window, cx| w.remove_password(window, cx)))).child(div().flex_1()))
                        .child(crate::fd::secondary("protect-cancel", tr("取消", "Cancel")).on_click(cx.listener(|w, _, _, cx| { w.protect = None; cx.notify(); })))
                        .child(crate::fd::primary("protect-ok", tr("确定", "OK"), family).on_click(cx.listener(|w, _, window, cx| w.protect_ok(window, cx)))),
                )
                .into_any_element(),
        )
    }

    /// The 打开… system panel.
    pub fn open_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Scripted runs answer the panel with `pick` (tools/harness).
        if let Some(paths) = crate::devtools::take_pick() {
            self.open_paths(paths,window,cx);
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(crate::settings::text("打开").into()),
            extensions: Some(chrome::open_extensions()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update_in(cx, |w, window, cx| {
                    w.open_paths(paths,window,cx);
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

    /// ⌘T: a blank document of the kind in front, a text one from the start page or a PDF.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let family = self.active_tab().map(|t| t.view.family()).filter(|f| chrome::NEW_KINDS.contains(f)).unwrap_or(pureoffice_opc::Family::Writer);
        self.new_of(family, window, cx);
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
        if self.tabs[ix].view.dirty(cx) && !self.back_up(cx) { return; }
        self.active = Some(ix);
        self.backstage = false;
        self.new_menu = false;
        let handle = self.tabs[ix].view.focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    /// Select the start page (the 首页 tab).
    pub fn show_home(&mut self, cx: &mut Context<Self>) {
        self.active = None;
        self.new_menu = false;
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
        if self.tabs[ix].view.pending_editor_close(window,cx) { return; }
        let id=self.tabs[ix].backup_id.clone();
        if self.after_save(ix,window,cx,move |w,saved,window,cx| {
            let Some(ix)=w.tabs.iter().position(|t|t.backup_id==id) else { return; };
            if saved { w.close_tab(ix,window,cx); }
            else { w.show_toast(crate::settings::tr("保存没有完成，标签未关闭", "Not saved; the tab was kept open").into(),cx); }
        }) { return; }
        if self.tabs[ix].view.dirty(cx) && self.tabs[ix].view.recovery_sensitive(cx) {
            self.confirm_close = Some(self.tabs[ix].backup_id.clone());
            cx.notify();
            return;
        }
        if self.tabs[ix].view.dirty(cx) && !self.write_backup_now(cx) { return; }
        if !self.tabs[ix].view.dirty(cx) {
            let id = self.tabs[ix].backup_id.clone();
            if let Err(e)=discard_backup(&id) {
                self.show_toast(crate::localized_format!("无法清理恢复副本，已阻止关闭：{}", "Could not remove the recovery copy; close was blocked: {}", e).into(), cx);
                return;
            }
        }
        self.remove_tab(ix, window, cx);
    }

    fn remove_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix>=self.tabs.len() { return; }
        self.tabs.remove(ix);
        self.list_backups_now();
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(i) if i > ix => Some(i - 1),
            Some(i) if i == ix => Some(ix.min(self.tabs.len() - 1)),
            other => other,
        };
        if let Some(i) = self.active {
            let handle = self.tabs[i].view.focus_handle(cx);
            window.focus(&handle);
        }
        cx.notify();
    }

    fn protected_close(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id)=self.confirm_close.take() else { return; };
        let Some(ix)=self.tabs.iter().position(|t|t.backup_id==id) else { return; };
        if save {
            if let Some(t)=self.tabs.get(ix) { t.view.save(false,window,cx); }
            return;
        }
        if let Err(e)=discard_backup(&id) {
            self.confirm_close=Some(id);
            self.show_toast(crate::localized_format!("未能清理受保护文档的恢复副本，已阻止关闭：{}", "Could not remove the protected document's recovery copy; close was blocked: {}", e).into(),cx);
            return;
        }
        self.remove_tab(ix,window,cx);
    }

    /// 文档恢复 › 恢复: re-open the backup as a tab.
    pub fn restore_backup(&mut self, meta: &BackupMeta, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| t.backup_id == meta.id) { return self.switch_tab(ix, window, cx); }
        let bytes = match pureoffice_core::recovery::read(&recovery_dir(), &meta.id) {
            Ok(bytes) => bytes,
            Err(e) => { self.show_toast(crate::localized_format!("无法恢复：{}", "Cannot restore: {}", e).into(), cx); return; }
        };
        let valid=valid_backup(&meta.kind,&meta.title,&bytes);
        if !valid { self.show_toast(crate::settings::tr("备份已损坏，原备份保留", "Backup is damaged; original backup retained").into(), cx); return; }
        let copy=Self::backup_meta_for_restore(meta);
        self.add_tab(DocOpen::Backup(copy, bytes), window, cx);
        self.arm_backup(cx);
        self.list_backups_now();
    }

    fn backup_meta_for_restore(meta:&BackupMeta)->BackupMeta {
        let mut copy=meta.clone();
        if copy.kind!="md"&&copy.kind!="md-recovery" {copy.path=None;}
        copy
    }

    /// 文档恢复 › 删除.
    pub fn remove_backup(&mut self, meta: &BackupMeta, cx: &mut Context<Self>) {
        if let Err(e)=discard_backup(&meta.id) { self.show_toast(crate::localized_format!("无法删除恢复副本：{}", "Could not remove recovery copy: {}", e).into(),cx); }
        self.list_backups_now();
        cx.notify();
    }

    /// ⌘S on the focused tab.
    pub fn save_active(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.active_tab() {
            t.view.save(as_copy, window, cx);
        }
    }

    /// What the status bar shows for the focused document (§6.7).
    pub fn status(&self, cx: &App) -> Option<StatusLine> {
        let t = self.active.and_then(|i| self.tabs.get(i))?;
        Some(t.view.status(cx))
    }

    /// The window-level toast (import errors, restore failures, …).
    pub fn show_toast(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.toast_scroll.set_offset(point(px(0.),px(0.)));
        self.toast_generation=self.toast_generation.wrapping_add(1);
        *self.toast.borrow_mut() = Some((text, Instant::now()));
        cx.notify();
        if !self.toast_hovered { self.schedule_toast_expiration(cx); }
    }

    fn schedule_toast_expiration(&mut self, cx: &mut Context<Self>) {
        let generation=self.toast_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_DURATION).await;
            let _ = this.update(cx, |w, cx| w.expire_toast(generation,cx));
        })
        .detach();
    }

    fn expire_toast(&mut self, generation:u64, cx:&mut Context<Self>) {
        if generation!=self.toast_generation || self.toast_hovered { return; }
        if self.toast.borrow().as_ref().is_some_and(|(_,started)|started.elapsed()>=TOAST_DURATION) { self.clear_toast(cx); }
    }

    fn set_toast_hovered(&mut self, hovered:bool, cx:&mut Context<Self>) {
        if self.toast.borrow().is_none() || self.toast_hovered==hovered { return; }
        self.toast_hovered=hovered;
        self.toast_generation=self.toast_generation.wrapping_add(1);
        if hovered { return; }
        if let Some((_,started))=self.toast.borrow_mut().as_mut() { *started=Instant::now(); }
        self.schedule_toast_expiration(cx);
    }

    fn dismiss_toast(&mut self, cx:&mut Context<Self>) {
        self.clear_toast(cx);
    }

    fn clear_toast(&mut self, cx:&mut Context<Self>) {
        if self.reset_toast() { cx.notify(); }
    }

    fn reset_toast(&mut self)->bool {
        if self.toast.borrow_mut().take().is_some() {
            self.toast_hovered=false;
            self.toast_generation=self.toast_generation.wrapping_add(1);
            self.toast_scroll.set_offset(point(px(0.),px(0.)));
            true
        } else {
            false
        }
    }

    // ---------- internals ----------

    fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    /// The active document has a modal up (dialog, save prompt, slide show):
    /// the chrome around it is shielded ([`chrome::modal_shield`]).
    fn doc_modal(&self, cx: &App) -> bool {
        !self.backstage && self.active_tab().is_some_and(|t| t.view.modal_open(cx))
    }

    /// The active tab's PDF view, if it is one (devtools `pdf-*` commands).
    #[cfg(feature = "devtools")]
    pub fn pdf_view(&self) -> Option<Entity<crate::pdfview::PdfView>> {
        self.active_tab().and_then(|t| t.view.view().downcast::<crate::pdfview::PdfView>().ok())
    }

    /// The active tab's Writer view, if it is one (devtools `writer-*` commands).
    #[cfg(feature = "devtools")]
    pub fn writer_view(&self) -> Option<Entity<crate::writer::WriterView>> {
        self.active_tab().and_then(|t| t.view.view().downcast::<crate::writer::WriterView>().ok())
    }

    /// What the Ribbon's 文件 button does (devtools `backstage` command —
    /// the button sits inside the titlebar-drag region, so synthesized clicks
    /// can't reach it).
    #[cfg(feature = "devtools")]
    pub fn harness_backstage(&mut self, open: bool, cx: &mut Context<Self>) {
        self.backstage = open && self.active.is_some();
        cx.notify();
    }

    /// The 帮助 › 关于 card (devtools `about` command, same as the menu item).
    #[cfg(feature = "devtools")]
    pub fn harness_about(&mut self, open: bool, cx: &mut Context<Self>) {
        self.about = open;
        cx.notify();
    }

    fn add_tab(&mut self, open: DocOpen, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match handle::load(open) {
            Ok(loaded)=>{ self.add_loaded(loaded,window,cx);true }
            Err(error)=>{ self.show_toast(error.into(),cx);false }
        }
    }

    fn add_loaded(&mut self, loaded: handle::Loaded, window: &mut Window, cx: &mut Context<Self>) {
        let backup_id = match &loaded {
            handle::Loaded::Other(_, DocOpen::Backup(m, _)) => m.id.clone(),
            _ => uuid::Uuid::new_v4().to_string(),
        };
        let view = handle::show(loaded, window, cx);
        let sub = view.subscribe(window, cx);
        self.backstage = false;
        self.new_menu = false;
        self.tabs.push(Tab { backup_id, view, _sub: sub });
        self.active = Some(self.tabs.len() - 1);
        let handle = self.tabs[self.tabs.len() - 1].view.focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    /// (Re)arm the 30s auto-backup for the focused tab (feature-map §5:
    /// "未命名文档在 文档恢复 中保留").
    fn arm_backup(&mut self, cx: &mut Context<Self>) {
        if self.backup_task.is_some() { return; }
        let secs = std::env::var("PURE_OFFICE_AUTOSAVE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(BACKUP_SECS);
        self.backup_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(secs)).await;
            let _ = this.update(cx, |w, cx| { w.backup_task = None; w.back_up(cx); });
        }));
    }

    /// The automatic backup of all dirty tabs, including background tabs and
    /// the home page: copied here, serialised and written in the background.
    /// `false`: a protected document's old copy could not be removed.
    fn back_up(&mut self, cx: &mut Context<Self>) -> bool {
        // One at a time: the changes since then get the next one.
        if self.backup_writing.is_some() { self.arm_backup(cx); return true; }
        let cleaned = self.drop_idle_backups(cx);
        let ids: Vec<String> = self.tabs.iter().filter(|t| t.wants_backup(cx)).map(|t| t.backup_id.clone()).collect();
        self.backup_writing = Some(cx.spawn(async move |this, cx| {
            let mut error = None;
            for id in ids {
                // Copied when its turn comes, so only one copy is in memory.
                let Ok(copy) = this.update(cx, |w, cx| w.tabs.iter().find(|t| t.backup_id == id && t.wants_backup(cx)).map(|t| t.backup(cx))) else { return };
                let Some(copy) = copy else { continue };
                if let Err(e) = cx.background_executor().spawn(async move { copy.write_aside() }).await { error = Some(e.to_string()); }
            }
            let _ = this.update(cx, |w, cx| {
                w.backup_writing = None;
                w.list_backups(cx);
                w.backup_failed(error, cx);
            });
        }));
        cleaned
    }

    /// The same before a tab, the window or the app closes: done on return.
    /// It overtakes an automatic backup that is still being written.
    fn write_backup_now(&mut self, cx: &mut Context<Self>) -> bool {
        self.backup_writing = None;
        let mut error = None;
        for t in self.tabs.iter().filter(|t| t.wants_backup(cx)) {
            if let Err(e) = t.backup(cx).write() { error = Some(e.to_string()); }
        }
        let failed = self.backup_failed(error, cx);
        let cleaned = self.drop_idle_backups(cx);
        self.list_backups_now();
        cleaned && !failed
    }

    /// Remove the copies of saved and protected tabs. `false`: one is left.
    fn drop_idle_backups(&mut self, cx: &mut Context<Self>) -> bool {
        let mut error = None;
        for t in self.tabs.iter().filter(|t| !t.wants_backup(cx)) {
            if let Err(e) = discard_backup(&t.backup_id) { error = Some(e.to_string()); }
        }
        let Some(e) = error else { return true };
        self.show_toast(crate::localized_format!("未能清理受保护文档的旧恢复副本，已阻止关闭或退出：{}", "Could not remove an old recovery copy for a protected document; close or quit was blocked: {}", e).into(),cx);
        false
    }

    /// Report a failed backup and try again later.
    fn backup_failed(&mut self, error: Option<String>, cx: &mut Context<Self>) -> bool {
        let Some(e) = error else { return false };
        self.show_toast(crate::localized_format!("自动恢复备份失败：{}", "Recovery backup failed: {}", e).into(), cx);
        self.arm_backup(cx);
        true
    }

    /// Read the list of recovery copies again. Every file is read whole to
    /// check it, so after an automatic backup this runs in the background.
    fn list_backups(&mut self, cx: &mut Context<Self>) {
        self.backup_listing = Some(cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async { backups() }).await;
            let _ = this.update(cx, |w, cx| {
                w.backup_list = list;
                if w.active.is_none() { cx.notify(); }
            });
        }));
    }

    fn list_backups_now(&mut self) {
        self.backup_listing = None;
        self.backup_list = backups();
    }

    fn command_active(&mut self, command: DocCommand, window: &mut Window, cx: &mut Context<Self>) {
        // ⌘P opens the print preview overlay for every component (the shell
        // turns the doc into PDF bytes, `PdfView` draws them).
        if matches!(command, DocCommand::Print) {
            self.open_print_preview(window, cx);
            return;
        }
        if let Some(t) = self.active_tab() {
            t.view.command(command, window, cx);
        }
    }

    fn dispatch_slides_history(&mut self,redo:bool,window:&mut Window,cx:&mut Context<Self>)->bool {
        let family=self.active_tab().map(|tab|tab.view.family());
        let shell_input_focused=self.search.read(cx).is_focused(window);
        dispatch_history_shortcut(family,shell_input_focused,redo,|command|self.command_active(command,window,cx))
    }

    /// The print preview shell: `pdf_bytes` → `PrintPreview`, Esc/Close
    /// drops it, 打印 sends the same bytes to the platform printer.
    fn open_print_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.active_tab() else { return };
        let title = t.view.title(cx).to_string();
        let Some(bytes) = t.view.pdf_bytes(window, cx) else {
            self.show_toast(crate::settings::tr("该组件不支持打印预览", "This component cannot print-preview").into(), cx);
            return;
        };
        let view = cx.new(|cx| crate::pdfview::PdfView::open(&DocOpen::Preview { title: title.clone(), bytes: bytes.clone() }, window, cx));
        // Focus the strip so its keys (pgup/pgdn, Esc→Cancel) reach it.
        window.focus(&view.read(cx).focus_handle(cx));
        let preview = cx.new(|_| crate::print_preview::PrintPreview::new(view.clone(), bytes, title));
        // Esc inside the preview's PdfView closes the overlay (focus returns
        // to the shell — the strip's FocusHandle dies with the entity).
        let sub = cx.subscribe_in(&view, window, |this, _v, ev: &DocViewEvent, window, cx| {
            if matches!(ev, DocViewEvent::Cancel) {
                this.preview = None;
                window.focus(&this.focus);
                cx.notify();
            }
        });
        self._subs.push(sub);
        self.preview = Some(preview);
        cx.notify();
    }

    /// 打印 inside the preview: the same bytes through the real print
    /// pipeline (PDFKit's `printOperationForPrintInfo:` on macOS). The
    /// harness never clicks this — the panel is native.
    pub(crate) fn print_preview_job(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.preview else { return };
        let (bytes, title) = p.read(cx).job();
        let parent = crate::printing::parent_of(window);
        self.show_toast(crate::settings::tr("文档打印中", "Printing…").into(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let res = crate::print_preview::print_bytes(bytes, title, parent, cx).await;
            let _ = this.update_in(cx, |w, _, cx| match res {
                Ok(_) => {
                    *w.toast.borrow_mut() = None;
                    cx.notify();
                }
                Err(e) => w.show_toast(e.into(), cx),
            });
        })
        .detach();
    }

    /// 关闭 inside the preview (the Esc path emits `DocViewEvent::Cancel`).
    pub(crate) fn close_print_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// The preview card `overlay()` draws while `self.preview` is open.
    fn print_preview_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Read the snapshot before `card` borrows `cx` mutably for listeners.
        let p = self.preview.as_ref()?;
        let (view, title) = { let r = p.read(cx); (r.view.clone(), r.title().to_string()) };
        Some(crate::print_preview::card(view, &title, cx))
    }

    /// ⌘W: a document tab closes itself; the start page closes the window.
    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_open_requests();
        match self.active {
            Some(ix) => self.close_tab(ix, window, cx),
            None => self.request_window_close(window, cx),
        }
    }

    /// `then` runs once tab `ix` is no longer being saved, with whether that
    /// worked. `false`: it is not being saved now.
    fn after_save(&self, ix: usize, window: &Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self,bool,&mut Window,&mut Context<Self>)+'static) -> bool {
        let (office,handle)=(cx.weak_entity(),window.window_handle());
        self.tabs[ix].view.when_saved(Box::new(move |saved,cx| {
            let _=handle.update(cx,|_,window,cx|office.update(cx,|w,cx|then(w,saved,window,cx)));
        }),cx)
    }

    fn request_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window,cx) { window.remove_window(); }
    }

    /// Whether the window can close now. If not it asks, or closes by itself
    /// once the save that is being written is done.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tabs.iter().any(|tab|tab.view.pending_editor_close(window,cx)) { return false; }
        if (0..self.tabs.len()).any(|ix|self.after_save(ix,window,cx,|w,_,window,cx|w.request_window_close(window,cx))) { return false; }
        let dirty=self.tabs.iter().any(|t|t.view.dirty(cx));
        let backup_ready=dirty||self.write_backup_now(cx);
        match window_close_decision(dirty,backup_ready) {
            QuitGuardDecision::Allow=>true,
            QuitGuardDecision::Confirm=>{self.confirm_window_close=true;cx.notify();false},
            QuitGuardDecision::Block=>false,
        }
    }

    fn discard_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.write_backup_now(cx) { return; }
        self.confirm_window_close=false;cx.notify();window.remove_window();
    }

    fn save_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_window_close=false;cx.notify();
        for t in &self.tabs { if t.view.dirty(cx) { t.view.save(false,window,cx); } }
        self.close_when_saved(window,cx);
    }

    fn close_when_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if (0..self.tabs.len()).any(|ix|self.after_save(ix,window,cx,|w,_,window,cx|w.close_when_saved(window,cx))) { return; }
        if self.tabs.iter().all(|t|!t.view.dirty(cx)) { if self.write_backup_now(cx) { window.remove_window(); } }
        else { self.show_toast(crate::settings::tr("请完成保存后再关闭窗口", "Finish saving before closing the window").into(),cx); }
    }

    fn quit_save_all(&mut self, cx: &mut Context<Self>) {
        self.confirm_quit=false;self.quit_dirty_titles.clear();self.quit_has_sensitive_changes=false;cx.notify();
        cx.defer(save_all_office_and_continue_quit);
    }

    fn quit_without_saving(&mut self, cx: &mut Context<Self>) {
        self.confirm_quit=false;self.quit_dirty_titles.clear();self.quit_has_sensitive_changes=false;cx.notify();
        cx.defer(crate::app::quit_confirmed_office);
    }

    // ---------- rendering ----------

    fn home_recovery(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().flex().flex_col().child(Self::heading("文档恢复", "Document recovery"));
        if self.backup_list.is_empty() {
            return page.child(
                div()
                    .pt(px(4.))
                    .text_size(px(13.))
                    .text_color(c(0x999999))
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
                                    .text_color(c(0x999999))
                                    .child(ui_text(format!("{where_} · {}", fmt_time(meta.saved_at)))),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("restore-{}",meta.id)))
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
                            .id(SharedString::from(format!("remove-backup-{}",meta.id)))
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

    /// The centered cards: About, 键盘快捷键 and the 退出保存确认 (§5).
    fn overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // 打印预览 covers everything when open, and takes the mouse from the
        // chrome under it (no Ribbon clicks or tooltips through the page).
        if self.preview.is_some() {
            return self.print_preview_card(cx).map(|card| div().absolute().inset_0().occlude().child(card).into_any_element());
        }
        if let Some(card) = self.unlock_card(cx) {
            return Some(mask(card));
        }
        if let Some(card) = self.protect_card(cx) {
            return Some(mask(card));
        }
        if self.about {
            return Some(mask(self.about_card(cx)));
        }
        if self.shortcuts {
            return Some(mask(self.shortcuts_card(cx)));
        }
        if let Some(id)=&self.confirm_close { return Some(mask(self.close_card(id,cx))); }
        if self.confirm_quit {
            let dirty: Vec<String> = if self.quit_dirty_titles.is_empty() {
                self.tabs.iter().filter(|t|t.view.dirty(cx)).map(|t|t.view.title(cx).to_string()).collect()
            } else { self.quit_dirty_titles.clone() };
            let mut message = if dirty.len() == 1 {
                crate::localized_format!("是否保存对“{}”的更改？", "Do you want to save changes to “{}”?", dirty[0].clone())
            } else {
                crate::localized_format!("是否保存对 {} 个文档的更改？", "Do you want to save changes to {} documents?", dirty.len())
            };
            if self.quit_has_sensitive_changes || self.tabs.iter().any(|t|t.view.dirty(cx)&&t.view.recovery_sensitive(cx)) {
                message.push_str(crate::settings::tr("\n受保护文档的更改不会自动恢复。", "\nProtected document changes are not automatically recovered."));
            }
            return Some(mask(self.confirm_card(message, cx)));
        }
        if self.confirm_window_close { return Some(mask(self.window_close_card(cx))); }
        None
    }

    /// About: icon, name, version, license; one 关闭.
    fn about_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tr = crate::settings::tr;
        crate::fd::card("about-card")
            .w(px(420.))
            .child(crate::fd::header(tr("关于 PureOffice", "About PureOffice"), cx.listener(|w, _, _, cx| { w.about = false; cx.notify(); })))
            .child(
                crate::fd::body()
                    .child(
                        div().flex().items_center().gap(px(16.))
                            .child(img(about_icon()).size(px(64.)).flex_shrink_0())
                            .child(div().flex().flex_col().gap(px(4.))
                                .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(APP_NAME))
                                .child(crate::fd::hint(crate::localized_format!("办公套件 · 版本 {}", "Office suite · Version {}", env!("CARGO_PKG_VERSION"))))),
                    )
                    .child(div().text_size(px(13.)).child(tr("一个窗口里的文字、表格、演示、PDF 和 Markdown。", "Documents, spreadsheets, presentations, PDF and Markdown in one window.")))
                    .child(crate::fd::hint("MIT License")),
            )
            .child(crate::fd::footer().child(crate::fd::secondary("about-close", tr("关闭", "Close")).on_click(cx.listener(|w, _, _, cx| { w.about = false; cx.notify(); }))))
    }

    /// 帮助 › 键盘快捷键: groups of (keys, action) rows.
    fn shortcuts_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = div().flex().flex_col().gap(px(2.));
        for (group, entries) in SHORTCUT_GROUPS {
            rows = rows.child(crate::fd::section(crate::settings::label(group)).pt(px(10.)).pb(px(4.)));
            for (keys, zh, en) in *entries {
                rows = rows.child(
                    div().h(px(28.)).flex().items_center().justify_between().border_b_1().border_color(fluent::divider())
                        .child(div().text_size(px(13.)).child(crate::settings::tr(zh, en)))
                        .child(div().px(px(6.)).py(px(1.)).rounded(px(4.)).bg(fluent::window_bg()).border_1().border_color(fluent::divider()).text_size(px(12.)).text_color(fluent::text_secondary()).child(crate::shortcuts::keys(keys))),
                );
            }
        }
        crate::fd::card("shortcuts-card")
            .w(px(440.))
            .max_h(px(560.))
            .child(crate::fd::header(crate::settings::tr("键盘快捷键", "Keyboard Shortcuts"), cx.listener(|w, _, _, cx| { w.shortcuts = false; cx.notify(); })))
            .child(div().id("shortcuts-scroll").flex_1().min_h_0().overflow_y_scroll().px(px(24.)).pb(px(20.)).child(rows))
    }

    fn confirm_card(&self, message: String, cx: &mut Context<Self>) -> impl IntoElement {
        let tr = crate::settings::tr;
        crate::fd::card("quit-card")
            .w(px(420.))
            .child(crate::fd::header(tr("退出 PureOffice", "Quit PureOffice"), cx.listener(|w, _, _, cx| { w.confirm_quit = false;w.quit_dirty_titles.clear();w.quit_has_sensitive_changes=false;cx.notify(); })))
            .child(crate::fd::body().child(div().text_size(px(13.)).child(ui_text(message))).child(crate::fd::hint(tr("不保存会明确丢弃受保护文档的更改；普通文档的恢复副本会保留到下次启动。", "Don't Save explicitly discards protected-document changes; ordinary recovery copies are kept until the next launch."))))
            .child(
                crate::fd::footer()
                    .child(crate::fd::secondary("quit-discard", tr("不保存", "Don't Save")).on_click(cx.listener(|w, _, _, cx| w.quit_without_saving(cx))))
                    .child(crate::fd::secondary("quit-cancel", tr("取消", "Cancel")).on_click(cx.listener(|w, _, _, cx| { w.confirm_quit = false;w.quit_dirty_titles.clear();w.quit_has_sensitive_changes=false;cx.notify(); })))
                    .child(crate::fd::primary("quit-save", tr("全部保存", "Save All"), pureoffice_opc::Family::Writer).on_click(cx.listener(|w, _, _, cx| w.quit_save_all(cx)))),
            )
    }

    fn window_close_card(&self,cx:&mut Context<Self>)->impl IntoElement {
        let tr=crate::settings::tr;
        let dirty:Vec<String>=self.tabs.iter().filter(|t|t.view.dirty(cx)).map(|t|t.view.title(cx).to_string()).collect();
        let mut message=if dirty.len()==1 {crate::localized_format!("是否保存对“{}”的更改？", "Do you want to save changes to “{}”?", dirty[0].clone())}
            else {crate::localized_format!("是否保存对 {} 个文档的更改？", "Do you want to save changes to {} documents?", dirty.len())};
        if self.tabs.iter().any(|t|t.view.dirty(cx)&&t.view.recovery_sensitive(cx)) {
            message.push_str(tr("\n受保护文档的更改不会自动恢复。", "\nProtected document changes are not automatically recovered."));
        }
        crate::fd::card("window-close-card").w(px(420.))
            .child(crate::fd::header(tr("关闭窗口", "Close window"),cx.listener(|w,_,_,cx|{w.confirm_window_close=false;cx.notify();})))
            .child(crate::fd::body().child(div().text_size(px(13.)).child(ui_text(message)))
                .child(crate::fd::hint(tr("不保存会明确丢弃受保护文档的更改；普通文档的恢复副本会保留。", "Discard explicitly loses protected-document changes; ordinary recovery copies are retained."))))
            .child(crate::fd::footer()
                .child(crate::fd::secondary("window-close-discard",tr("丢弃", "Discard")).on_click(cx.listener(|w,_,window,cx|w.discard_window_close(window,cx))))
                .child(crate::fd::secondary("window-close-cancel",tr("取消", "Cancel")).on_click(cx.listener(|w,_,_,cx|{w.confirm_window_close=false;cx.notify();})))
                .child(crate::fd::primary("window-close-save",tr("保存", "Save"),pureoffice_opc::Family::Writer).on_click(cx.listener(|w,_,window,cx|w.save_window_close(window,cx)))))
    }

    fn close_card(&self, id: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let title=self.tabs.iter().find(|t|t.backup_id==id).map(|t|t.view.title(cx).to_string()).unwrap_or_default();
        crate::fd::card("protected-close-card").w(px(420.))
            .child(crate::fd::header(crate::localized_format!("保存更改：{}", "Save changes: {}", title), cx.listener(|w,_,_,cx|{w.confirm_close=None;cx.notify();})))
            .child(crate::fd::body().child(crate::fd::hint(crate::settings::tr("受保护文档没有恢复副本。保存会保留文档打开；保存成功后可再次关闭。", "Protected documents have no recovery copy. Save keeps the document open; close it again after saving succeeds."))))
            .child(crate::fd::footer()
                .child(crate::fd::secondary("protected-close-discard",crate::settings::tr("丢弃", "Discard")).on_click(cx.listener(|w,_,window,cx|w.protected_close(false,window,cx))))
                .child(crate::fd::secondary("protected-close-cancel",crate::settings::tr("取消", "Cancel")).on_click(cx.listener(|w,_,_,cx|{w.confirm_close=None;cx.notify();})))
                .child(crate::fd::primary("protected-close-save",crate::settings::tr("保存", "Save"),pureoffice_opc::Family::Writer).on_click(cx.listener(|w,_,window,cx|w.protected_close(true,window,cx)))))
    }
}

fn quit_menu_item()->MenuItem {
    MenuItem::action(crate::settings::tr("退出 PureOffice", "Quit PureOffice"),crate::app::Quit)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum QuitGuardDecision { Allow, Confirm, Block }

fn app_quit_decision(dirty_windows:usize,backup_ready:bool,explicitly_discarded:bool)->QuitGuardDecision {
    if !backup_ready { QuitGuardDecision::Block }
    else if dirty_windows>0&&!explicitly_discarded { QuitGuardDecision::Confirm }
    else { QuitGuardDecision::Allow }
}

fn window_close_decision(dirty:bool,backup_ready:bool)->QuitGuardDecision {
    if !backup_ready { QuitGuardDecision::Block }
    else if dirty { QuitGuardDecision::Confirm }
    else { QuitGuardDecision::Allow }
}

fn quit_save_retry_notice(sensitive:bool)->(&'static str,&'static str) {
    if sensitive {
        ("请完成保存后再退出；受保护文档的更改没有恢复副本","Finish saving before quitting; protected changes have no recovery copy")
    } else {
        ("请完成保存后再退出；恢复副本已保留","Finish saving before quitting; recovery copies were retained")
    }
}

fn aggregate_quit_prompt(windows:impl IntoIterator<Item=(Vec<String>,bool)>)->(Vec<String>,bool) {
    let mut titles=Vec::new();let mut sensitive=false;
    for (mut window_titles,window_sensitive) in windows { titles.append(&mut window_titles);sensitive|=window_sensitive; }
    (titles,sensitive)
}

struct DirtyOfficeWindow { handle:AnyWindowHandle, titles:Vec<String>, sensitive:bool }

fn inspect_office_windows(cx:&mut App,write_backups:bool)->(Vec<DirtyOfficeWindow>,bool) {
    let mut dirty=Vec::new();let mut backup_ready=true;
    for handle in cx.windows() {
        let result=cx.update_window(handle,|root,_,cx| {
            let view=root.downcast::<OfficeWindow>().ok()?;
            Some(view.update(cx,|office,cx| {
                let ready=!write_backups||office.write_backup_now(cx);
                let titles:Vec<String>=office.tabs.iter().filter(|t|t.view.dirty(cx)).map(|t|t.view.title(cx).to_string()).collect();
                let sensitive=office.tabs.iter().any(|t|t.view.dirty(cx)&&t.view.recovery_sensitive(cx));
                (ready,titles,sensitive)
            }))
        });
        match result {
            Ok(Some((ready,titles,sensitive)))=>{
                backup_ready&=ready;
                if !titles.is_empty() { dirty.push(DirtyOfficeWindow{handle,titles,sensitive}); }
            }
            Ok(None)=>{},
            Err(_)=>backup_ready=false,
        }
    }
    (dirty,backup_ready)
}

fn pending_editor_in_any_office_window(cx:&mut App)->bool {
    for handle in cx.windows() {
        let result=cx.update_window(handle,|root,window,cx| {
            let view=root.downcast::<OfficeWindow>().ok()?;
            Some(view.update(cx,|office,cx|office.tabs.iter().any(|tab|tab.view.pending_editor_close(window,cx))))
        });
        if matches!(result,Ok(Some(true))) { return true; }
    }
    false
}

/// `then` runs once a save that is being written in some window is done.
/// `false`: none is.
fn after_any_save(cx:&mut App,then:fn(&mut App))->bool {
    cx.windows().into_iter().any(|handle|cx.update_window(handle,|root,_,cx| {
        let Ok(view)=root.downcast::<OfficeWindow>() else { return false; };
        view.read(cx).tabs.iter().any(|t|t.view.when_saved(Box::new(move |_,cx|then(cx)),cx))
    }).unwrap_or(false))
}

pub(crate) fn request_app_quit(cx:&mut App)->bool {
    if pending_editor_in_any_office_window(cx) || after_any_save(cx,crate::app::quit) { return false; }
    let (dirty,backup_ready)=inspect_office_windows(cx,true);
    match app_quit_decision(dirty.len(),backup_ready,false) {
        QuitGuardDecision::Allow=>true,
        QuitGuardDecision::Block=>false,
        QuitGuardDecision::Confirm=>{
            let active=cx.active_window();
            let target=dirty.iter().find(|w|active.as_ref().is_some_and(|a|a==&w.handle)).unwrap_or(&dirty[0]);
            let activate=active!=Some(target.handle);
            let (titles,sensitive)=aggregate_quit_prompt(dirty.iter().map(|w|(w.titles.clone(),w.sensitive)));
            let _=cx.update_window(target.handle,|root,window,cx| {
                if let Ok(view)=root.downcast::<OfficeWindow>() {
                    view.update(cx,|office,cx| {
                        office.confirm_quit=true;office.quit_dirty_titles=titles;office.quit_has_sensitive_changes=sensitive;
                        window.focus(&office.focus);cx.notify();
                    });
                    if activate { window.activate_window(); }
                }
            });
            false
        }
    }
}

pub(crate) fn prepare_confirmed_app_quit(cx:&mut App)->bool {
    if pending_editor_in_any_office_window(cx) || after_any_save(cx,crate::app::quit_confirmed_office) { return false; }
    let (dirty,backup_ready)=inspect_office_windows(cx,true);
    app_quit_decision(dirty.len(),backup_ready,true)==QuitGuardDecision::Allow
}

fn save_all_office_and_continue_quit(cx:&mut App) {
    for handle in cx.windows() {
        let result=cx.update_window(handle,|root,window,cx| {
            let Ok(view)=root.downcast::<OfficeWindow>() else {return;};
            view.update(cx,|office,cx| {
                office.confirm_quit=false;office.quit_dirty_titles.clear();office.quit_has_sensitive_changes=false;
                for t in &office.tabs { if t.view.dirty(cx) { t.view.save(false,window,cx); } }
                cx.notify();
            });
        });
        if result.is_err() { return; }
    }
    continue_quit_when_saved(cx);
}

fn continue_quit_when_saved(cx:&mut App) {
    if after_any_save(cx,continue_quit_when_saved) { return; }
    let (dirty,backup_ready)=inspect_office_windows(cx,false);
    match app_quit_decision(dirty.len(),backup_ready,false) {
        QuitGuardDecision::Allow=>crate::app::quit(cx),
        QuitGuardDecision::Confirm=>{
            if let Some(target)=dirty.first() {
                let notice=quit_save_retry_notice(dirty.iter().any(|w|w.sensitive));
                let _=cx.update_window(target.handle,|root,_,cx| {
                    if let Ok(view)=root.downcast::<OfficeWindow>() {
                        view.update(cx,|office,cx|office.show_toast(crate::settings::tr(notice.0,notice.1).into(),cx));
                    }
                });
            }
        }
        QuitGuardDecision::Block=>{}
    }
}

pub(crate) fn request_close_active_window(cx:&mut App) {
    let Some(handle)=cx.active_window() else { return; };
    cx.defer(move |cx| {
        let _=cx.update_window(handle,|root,window,cx| {
            if let Ok(view)=root.downcast::<OfficeWindow>() {
                view.update(cx,|office,cx|office.request_window_close(window,cx));
            }
        });
    });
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
            ("⌘T", "新建标签", "New Tab"),
            ("⌃⇥", "下一个标签", "Next Tab"),
            ("⌃⇧⇥", "上一个标签", "Previous Tab"),
        ],
    ),
];

/// The dim mask behind a centered card (same shape as transfer.rs's mask).
fn mask(dialog: impl IntoElement) -> AnyElement {
    deferred(div().absolute().inset_0().occlude().flex().items_center().justify_center().p(px(16.)).bg(crate::fd::scrim_color()).child(dialog)).into_any_element()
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

impl Focusable for OfficeWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for OfficeWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_window(window, cx)
    }
}

impl OfficeWindow {
    fn render_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        self.shell_frame_context.set((window.viewport_size(),window.needs_draw()));
        // Expire the toast mid-frame cheaply (the timer task also clears it).
        if !self.toast_hovered && self.toast.borrow().as_ref().is_some_and(|(_, t)| t.elapsed() >= TOAST_DURATION) { self.reset_toast(); }
        let body: AnyElement = match self.active {
            Some(ix) => self.tabs.get(ix).map(|t| t.view.view().into_any_element()).unwrap_or_else(|| div().into_any_element()),
            None => self.start_page(window, cx).into_any_element(),
        };
        let body = match self.backstage { true => self.backstage_page(cx).unwrap_or(body), false => body };
        // The Ribbon belongs to the window (M3/D1): the active tab supplies it.
        let (title, ribbon, status) = self.strips(window, cx);
        // A document modal shields the Ribbon like the title bar and status bar.
        let modal = self.doc_modal(cx);
        let ribbon = ribbon.map(|r| div().relative().flex_none().child(r).when(modal, |d| d.child(chrome::modal_shield("ribbon-modal-shield", false))));
        let toast_scroll=self.toast_scroll.clone();
        let toast_bounds=self.toast_bounds.clone();
        let toast = self.toast.borrow().as_ref().map(|(text, _)| {
            deferred(
                div()
                    .id("office-toast-layer")
                    .debug_selector(||"office-toast-layer".to_string())
                    .absolute()
                    .bottom(px(48.))
                    .left(px(16.))
                    .right(px(16.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("office-toast-card")
                            .debug_selector(||"office-toast-card".to_string())
                            .w_full()
                            .max_w(px(720.))
                            .max_h(px(160.))
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .track_scroll(&toast_bounds)
                            .block_mouse_except_scroll()
                            .on_mouse_move(cx.listener(|w,_,_,cx|w.set_toast_hovered(true,cx)))
                            // Leaving the card ends the pause even onto an element that blocks the
                            // window's own mouse-move (the Windows title bar's drag area).
                            .on_hover(cx.listener(|w,hovered:&bool,_,cx|if !*hovered {w.set_toast_hovered(false,cx)}))
                            .on_scroll_wheel(cx.listener(|w,_,_,cx|{w.set_toast_hovered(true,cx);cx.stop_propagation();}))
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(if theme::dark() { theme::rgbaf(0x3b, 0x3b, 0x3b, 1.) } else { theme::rgbaf(0x33, 0x33, 0x33, 1.) })
                            .text_color(theme::rgbaf(0xff, 0xff, 0xff, 1.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .shadow_lg()
                            .child(div().h(px(24.)).flex_none().flex().justify_end().child(
                                div()
                                    .id("office-toast-close")
                                    .debug_selector(||"office-toast-close".to_string())
                                    .size(px(24.))
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(18.))
                                    .hover(|s|s.bg(theme::ca(if theme::dark() { craft::N1000 } else { craft::N00 },0.18)))
                                    .on_click(cx.listener(|w,_,_,cx|{w.dismiss_toast(cx);cx.stop_propagation();}))
                                    .child(ui_text("×")),
                            ))
                            .child(
                                div()
                                    .id("office-toast-scroll")
                                    .debug_selector(||"office-toast-scroll".to_string())
                                    .max_h(px(112.))
                                    .overflow_y_scroll()
                                    .track_scroll(&toast_scroll)
                                    .child(div().id("office-toast-message").debug_selector(||"office-toast-message".to_string()).w_full().min_w_0().child(ui_para(text.clone()))),
                            ),
                    ),
            )
            .into_any_element()
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context(office_key_context(self.active_tab().map(|tab|tab.view.family())))
            .on_mouse_move(cx.listener(|w,event:&gpui::MouseMoveEvent,_,cx|{
                let bounds=w.toast_bounds.bounds();
                let hovered=w.toast.borrow().is_some()&&event.position.x>=bounds.left()&&event.position.x<=bounds.right()&&event.position.y>=bounds.top()&&event.position.y<=bounds.bottom();
                w.set_toast_hovered(hovered,cx);
            }))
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
            .on_action(cx.listener(|w, _: &crate::editor::keymap::Undo, window, cx| {
                if w.dispatch_slides_history(false,window,cx) {cx.stop_propagation();} else {cx.propagate();}
            }))
            .on_action(cx.listener(|w, _: &crate::editor::keymap::Redo, window, cx| {
                if w.dispatch_slides_history(true,window,cx) {cx.stop_propagation();} else {cx.propagate();}
            }))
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
            .on_action(cx.listener(|w, _: &NewTab, window, cx| w.new_tab(window, cx)))
            .on_action(|_: &crate::app::OpenSettings, _, cx| chrome::open_notes_view(crate::app::View::Settings, cx))
            .on_action(|_: &OpenTrash, _, cx| chrome::open_notes_view(crate::app::View::Trash, cx))
            .on_key_down(cx.listener(|w, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key != "escape" { return }
                if w.new_menu { w.close_new_menu(window, cx); } else if w.backstage { w.close_backstage(window, cx); } else { return }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|w, _: &PrevTab, window, cx| w.cycle_tab(true, window, cx)))
            .on_action(cx.listener(|w, _: &NextTab, window, cx| w.cycle_tab(false, window, cx)))
            .on_action(cx.listener(|w, _: &ShowHome, _, cx| w.show_home(cx)))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_action(|_: &crate::app::ToggleFullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|w, _: &About, _, cx| {
                w.about = true;
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ShowWelcome, _, cx| w.show_home(cx)))
            .on_action(cx.listener(|w, _: &ShowShortcuts, _, cx| {
                w.shortcuts = true;
                cx.notify();
            }))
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
            .child(title)
            .children(ribbon)
            .child(div().flex_1().min_h_0().min_w_0().w_full().flex().flex_col().child(body))
            .children(status)
            .children(toast)
            .children(self.opening_card(cx))
            .children(self.overlay(cx))
            .into_any_element()
    }
}

/// The tab strip / start page glyph of a component.
pub fn family_icon(f: pureoffice_opc::Family) -> &'static str {
    use pureoffice_opc::Family::*;
    match f {
        Writer => "office-icons/word.svg",
        Sheet => "office-icons/sheet.svg",
        Slides => "office-icons/slides.svg",
        Pdf => "office-icons/pdf.svg",
        Markdown => "office-icons/markdown.svg",
    }
}

#[cfg(test)]
mod backup_tests {
    use super::{decrypted_family,valid_backup,DocOpen,BackupMeta,OfficeWindow};
    use pureoffice_opc::{FileKind,Family,Package};

    #[test]
    fn macro_backup_validation_and_routing() {
        let w=pureoffice_sheet::Workbook::new("macro");
        let mut sheet=Package::read(&w.save(FileKind::Xlsm).unwrap()).unwrap();
        sheet.put("xl/vbaProject.bin",b"opaque sheet VBA".to_vec(),Some("application/vnd.ms-office.vbaProject"));
        let mut p=pureoffice_slides::Presentation::new();
        let mut slides=Package::read(&p.save_as(FileKind::Pptm).unwrap()).unwrap();
        slides.put("ppt/vbaProject.bin",b"opaque slides VBA".to_vec(),Some("application/vnd.ms-office.vbaProject"));
        let sb=sheet.write();let pb=slides.write();
        for (kind,bytes,family) in [("xlsm",&sb,Family::Sheet),("xlsx",&sb,Family::Sheet),("pptm",&pb,Family::Slides),("pptx",&pb,Family::Slides)] {
            let before=bytes.clone();assert!(valid_backup(kind,"macro",bytes));
            let meta=BackupMeta {id:"macro-test".into(),title:"macro".into(),path:None,saved_at:0,kind:kind.into()};
            assert_eq!(DocOpen::Backup(meta,bytes.clone()).family().unwrap(),family);
            assert_eq!(*bytes,before);
        }
        assert!(!valid_backup("xlsm","wrong family",&pb));
        assert!(!valid_backup("pptm","wrong family",&sb));
        assert!(!valid_backup("xlsm","broken",b"broken"));
        assert!(!valid_backup("pptm","broken",b"broken"));
        let restored=pureoffice_sheet::Workbook::open(&sb,pureoffice_opc::sniff(&sb,"xlsx"),"restored").unwrap();
        assert_eq!(restored.kind,FileKind::Xlsm);
        let saved=Package::read(&restored.save(FileKind::Xlsm).unwrap()).unwrap();
        assert_eq!(saved.get("xl/vbaProject.bin"),Some(&b"opaque sheet VBA"[..]));
    }

    #[test]
    fn restoring_markdown_backup_keeps_only_its_source_base() {
        let path=std::env::temp_dir().join("source.md");
        let meta=BackupMeta {id:"markdown-recovery".into(),title:"source".into(),path:Some(path.clone()),saved_at:0,kind:"md-recovery".into()};
        assert_eq!(OfficeWindow::backup_meta_for_restore(&meta).path,Some(path.clone()));
        let other=BackupMeta {kind:"writer-recovery".into(),..meta};
        assert_eq!(OfficeWindow::backup_meta_for_restore(&other).path,None);
    }

    #[test]
    fn decrypted_ooxml_routes_by_content_and_unknown_packages_do_not_use_extension() {
        assert_eq!(decrypted_family(FileKind::Docx).unwrap(),Family::Writer);
        assert_eq!(decrypted_family(FileKind::Xlsx).unwrap(),Family::Sheet);
        assert_eq!(decrypted_family(FileKind::Pptx).unwrap(),Family::Slides);
        let mut unknown=Package::new(); unknown.put("x/main.xml","<a/>",Some("application/vnd.example.unknown"));
        let bytes=unknown.write();
        assert_eq!(pureoffice_opc::sniff(&bytes,"docx"),FileKind::Docx);
        let kind=pureoffice_opc::sniff(&bytes,"");
        assert_eq!(kind,FileKind::Unknown);
        assert!(decrypted_family(kind).is_err());
    }
}

#[cfg(test)]
mod history_shortcut_tests {
    use super::{dispatch_history_shortcut,office_key_context,DocCommand};
    use pureoffice_opc::Family;

    #[test]
    fn office_history_shortcut_dispatches_commands_only_for_slides() {
        let mut commands=Vec::new();
        assert_eq!(office_key_context(Some(Family::Slides)),"Office SlidesHistory");
        assert_eq!(office_key_context(Some(Family::Writer)),"Office");
        let slide_context=gpui::KeyContext::parse(office_key_context(Some(Family::Slides))).unwrap();
        assert!(slide_context.contains("Office"));
        assert!(slide_context.contains("SlidesHistory"));
        assert!(!slide_context.contains("Slides"));
        let writer_context=gpui::KeyContext::parse(office_key_context(Some(Family::Writer))).unwrap();
        assert!(writer_context.contains("Office"));
        assert!(!writer_context.contains("SlidesHistory"));
        let binding=gpui::KeyBinding::new("secondary-z",crate::editor::keymap::Undo,Some(super::SLIDES_HISTORY_KEY_CONTEXT));
        let predicate=binding.predicate().unwrap();
        assert_eq!(predicate.depth_of(std::slice::from_ref(&slide_context)),Some(1));
        assert!(predicate.depth_of(std::slice::from_ref(&writer_context)).is_none());
        assert!(dispatch_history_shortcut(Some(Family::Slides),false,false,|command|commands.push(command)));
        assert!(matches!(commands.as_slice(),[DocCommand::Undo]));
        commands.clear();
        assert!(dispatch_history_shortcut(Some(Family::Slides),false,true,|command|commands.push(command)));
        assert!(matches!(commands.as_slice(),[DocCommand::Redo]));
        commands.clear();
        assert!(!dispatch_history_shortcut(Some(Family::Writer),false,false,|command|commands.push(command)));
        assert!(commands.is_empty());
        assert!(!dispatch_history_shortcut(None,false,true,|command|commands.push(command)));
        assert!(!dispatch_history_shortcut(Some(Family::Slides),true,false,|command|commands.push(command)));
        assert!(commands.is_empty());
    }
}

// F11 is the Windows/Linux default only; on macOS the module would be all dead code.
#[cfg(all(test, not(target_os = "macos")))]
mod fullscreen_shortcut_tests {
    use super::OfficeWindow;
    use gpui::TestAppContext;

    static TEST_LOCK:std::sync::Mutex<()>=std::sync::Mutex::new(());

    #[gpui::test]
    fn f11_toggles_window_fullscreen_from_writer_body(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        cx.update(crate::app::bind_keys);
        cx.update(super::bind_keys);
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|{
            office.update(app,|w,cx|w.new_doc(window,cx));
            window.draw(app).clear();
        });
        let writer=cx.update(|_,app|office.read(app).active_writer_for_test());
        cx.update(|window,app|{
            let focus=writer.read(app).focus.clone();
            window.focus(&focus);
            window.draw(app).clear();
            assert!(focus.is_focused(window));
            assert!(!window.is_fullscreen());
        });
        cx.simulate_keystrokes("f11");
        assert!(cx.update(|window,_|window.is_fullscreen()));
        cx.simulate_keystrokes("f11");
        assert!(!cx.update(|window,_|window.is_fullscreen()));
    }
}

#[cfg(test)]
mod print_preview_tests {
    use super::OfficeWindow;
    use gpui::{Modifiers, TestAppContext};

    /// 视图 › 打印预览 in 文字 opens the preview (the ⌘P path), and the
    /// preview's 返回 clears the macOS traffic lights.
    #[gpui::test]
    fn writer_view_tab_print_preview_opens_clear_of_the_traffic_lights(cx:&mut TestAppContext) {
        let _settings=crate::settings::test_preferences_guard();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|{office.update(app,|w,cx|w.new_doc(window,cx));window.draw(app).clear();});
        let writer=cx.update(|_,app|office.read(app).active_writer_for_test());
        cx.update(|window,app|{writer.update(app,|v,_|v.ribbon.tab=5);window.draw(app).clear();});
        let button=cx.debug_bounds("rb-print-preview").expect("视图 › 打印预览");
        cx.simulate_click(button.center(),Modifiers::none());
        assert!(cx.update(|_,app|office.read(app).preview.is_some()),"the ribbon button opens 打印预览");
        cx.update(|window,app|window.draw(app).clear());
        let back=cx.debug_bounds("pp-close").expect("返回");
        assert!(f32::from(back.left())>=super::TRAFFIC_GAP,"返回 at {:?}",back);
    }
}

#[cfg(test)]
mod saving_tests;

#[cfg(test)]
mod open_failure_atomicity_tests {
    use super::{BackupMeta,DocCommand,DocOpen,DocView,OfficeWindow,TOAST_DURATION,read_docopen_file};
    use crate::model::{Block,Document};
    use crate::writer::WriterView;
    use gpui::{App,Entity,Focusable,Modifiers,ScrollDelta,ScrollWheelEvent,TestAppContext,VisualTestContext,point,px,size};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration,Instant};

    pub(super) static TEST_LOCK:std::sync::Mutex<()>=std::sync::Mutex::new(());

    struct Fixtures(PathBuf);

    impl Fixtures {
        fn new()->Self {
            let path=std::env::temp_dir().join(format!("pureoffice-open-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self,name:&str,bytes:&[u8])->PathBuf {
            let path=self.0.join(name);
            std::fs::write(&path,bytes).unwrap();
            path
        }

        fn sparse_zip_over_limit(&self,name:&str)->PathBuf {
            let path=self.0.join(name);
            let mut file=std::fs::File::create(&path).unwrap();
            std::io::Write::write_all(&mut file,b"PK\x03\x04").unwrap();
            file.set_len(pureoffice_opc::ZipLimits::default().max_input_bytes+1).unwrap();
            path
        }
    }

    impl Drop for Fixtures {
        fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); }
    }

    fn sparse_marker(path:&std::path::Path)->(u64,[u8;4],[u8;4]) {
        let len=std::fs::metadata(path).unwrap().len();
        let mut file=std::fs::File::open(path).unwrap();
        let mut head=[0;4];
        std::io::Read::read_exact(&mut file,&mut head).unwrap();
        std::io::Seek::seek(&mut file,std::io::SeekFrom::End(-4)).unwrap();
        let mut tail=[0;4];
        std::io::Read::read_exact(&mut file,&mut tail).unwrap();
        (len,head,tail)
    }

    fn docx(text:&str)->Vec<u8> {
        let doc=Document {blocks:vec![Block::text(text)],..Default::default()};
        crate::docx::export(&doc,&crate::docx::Options::default()).bytes
    }

    #[gpui::test]
    fn docx_save_conflict_keeps_external_version_until_confirmed(cx:&mut TestAppContext) {
        let fixtures=Fixtures::new();
        let path=fixtures.write("conflict.docx",&docx("opened version"));
        let (open,_)=DocOpen::File(path.clone()).prepare().unwrap();
        let (writer,cx)=cx.add_window_view(|window,cx|WriterView::from_open(&open,window,cx));
        let save=|as_copy,cx:&mut VisualTestContext|{cx.update(|window,cx|writer.update(cx,|v,cx|v.save(as_copy,window,cx)));cx.run_until_parked();};
        let text=|path:&std::path::Path|crate::docx::import(&std::fs::read(path).unwrap(),&crate::docx::ImportOptions::default()).unwrap().doc.blocks[0].text.plain_text();

        save(false,cx);
        assert!(!cx.has_pending_prompt());
        let external=docx("external version with additional text");
        std::fs::write(&path,&external).unwrap();
        save(false,cx);
        assert_eq!(cx.pending_prompt().unwrap().0,crate::settings::tr("保存冲突","Save conflict"));
        assert_eq!(std::fs::read(&path).unwrap(),external);
        cx.simulate_prompt_answer(crate::settings::tr("取消","Cancel"));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(),external);

        save(false,cx);
        cx.simulate_prompt_answer(crate::settings::tr("覆盖","Overwrite"));
        cx.run_until_parked();
        assert_eq!(text(&path),"opened version");
        save(false,cx);
        assert!(!cx.has_pending_prompt());

        std::fs::write(&path,&external).unwrap();
        let copy=fixtures.0.join("copy.docx");
        save(true,cx);
        cx.simulate_new_path_selection(|_|Some(copy.clone()));
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert_eq!(text(&copy),"opened version");
        assert_eq!(std::fs::read(&path).unwrap(),external);
    }

    #[test]
    fn prepared_zip_routes_writer_sheet_and_slides_without_reopening() {
        let fixtures=Fixtures::new();
        let writer=docx("prepared writer");
        let sheet=pureoffice_sheet::Workbook::new("prepared sheet").save(pureoffice_opc::FileKind::Xlsx).unwrap();
        let mut presentation=pureoffice_slides::Presentation::new();
        let slides=presentation.save_as(pureoffice_opc::FileKind::Pptx).unwrap();
        let cases=[
            ("writer.bin",writer,pureoffice_opc::FileKind::Docx,pureoffice_opc::Family::Writer),
            ("sheet.bin",sheet,pureoffice_opc::FileKind::Xlsx,pureoffice_opc::Family::Sheet),
            ("slides.bin",slides,pureoffice_opc::FileKind::Pptx,pureoffice_opc::Family::Slides),
        ];
        for (name,source,expected_kind,expected_family) in cases {
            let path=fixtures.write(name,&source);
            let (open,family)=DocOpen::File(path.clone()).prepare().unwrap();
            assert_eq!(family,expected_family);
            let DocOpen::PreparedZip {path:prepared_path,bytes,kind,..}=&open else { panic!("ZIP file was not prepared"); };
            assert_eq!(prepared_path,&path);
            assert_eq!(*kind,expected_kind);
            let (read_path,opened)=read_docopen_file(&open).unwrap();
            assert_eq!(read_path,path);
            assert!(Arc::ptr_eq(bytes,&opened.bytes));
            assert_eq!(opened.kind,Some(expected_kind));
            assert!(opened.protected_origin.is_none());
            assert_eq!(opened.bytes.as_slice(),source.as_slice());
            match family {
                pureoffice_opc::Family::Writer=>assert!(WriterView::prepare_file_open(&open).is_ok()),
                pureoffice_opc::Family::Sheet=>assert!(pureoffice_sheet::Workbook::open(opened.bytes.as_slice(),expected_kind,name).is_ok()),
                pureoffice_opc::Family::Slides=>assert!(pureoffice_slides::Presentation::open(opened.bytes.as_slice()).is_ok()),
                _=>panic!("ZIP fixture routed to a non-Office family"),
            }
        }
    }

    #[test]
    fn prepared_zip_reader_keeps_original_arc_after_path_replacement() {
        let fixtures=Fixtures::new();
        let original=docx("prepared original");
        let replacement=docx("replacement at the same path");
        let path=fixtures.write("replaced.bin",&original);
        let (open,family)=DocOpen::File(path.clone()).prepare().unwrap();
        assert_eq!(family,pureoffice_opc::Family::Writer);
        let DocOpen::PreparedZip {bytes,kind,..}=&open else { panic!("ZIP file was not prepared"); };
        assert_eq!(*kind,pureoffice_opc::FileKind::Docx);
        std::fs::write(&path,&replacement).unwrap();
        let (read_path,opened)=read_docopen_file(&open).unwrap();
        assert_eq!(read_path,path);
        assert!(Arc::ptr_eq(bytes,&opened.bytes));
        assert_eq!(opened.bytes.as_slice(),original.as_slice());
        assert_eq!(opened.kind,Some(pureoffice_opc::FileKind::Docx));
        assert!(opened.protected_origin.is_none());
    }

    #[test]
    fn file_family_and_prepare_propagate_open_errors() {
        let fixtures=Fixtures::new();
        let missing=fixtures.0.join("missing.docx");
        assert!(DocOpen::File(missing.clone()).family().is_err());
        assert!(DocOpen::File(missing).prepare().is_err());
    }

    #[gpui::test]
    fn writer_first_save_and_save_as_refresh_recent(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|office.update(app,|w,cx|w.new_doc(window,cx)));
        let writer=cx.update(|_,app|office.read(app).active_writer_for_test());
        for name in ["first-save.docx","save-as.docx"] {
            let path=fixtures.0.join(name);
            cx.update(|window,app|writer.update(app,|view,cx|view.save_to(path.clone(),window,cx)));
            cx.run_until_parked();
            cx.update(|_,app| {
                assert!(path.is_file());
                assert_eq!(writer.read(app).path.as_ref(),Some(&path));
                let expected=office.read(app).tabs[0].view.path(app).unwrap();
                let recent=super::recent_docs();
                assert!(recent.iter().any(|doc|doc.path==expected && doc.path.is_absolute()),"saved path missing from recent.json: {}",path.display());
                assert!(office.read(app).recent.iter().any(|doc|doc.path==expected),"home recent list was not refreshed");
            });
            let recent_path=cx.update(|_,app|office.read(app).recent.iter().find(|doc|doc.path==path).unwrap().path.clone());
            cx.update(|window,app|office.update(app,|w,cx|w.open_path(recent_path,window,cx)));
            cx.run_until_parked();
            cx.update(|_,app| {
                let state=office.read(app);
                assert_eq!(state.tabs.len(),1,"reopening a saved recent file must reuse its tab");
                assert_eq!(state.active_writer_for_test(),writer);
            });
        }
        let missing=fixtures.0.join("missing").join("failed.docx");
        cx.update(|window,app|writer.update(app,|view,cx|view.save_to(missing.clone(),window,cx)));
        cx.run_until_parked();
        assert!(!super::recent_docs().iter().any(|doc|doc.path==missing));
    }

    fn unsupported_docx()->Vec<u8> {
        let mut package=pureoffice_opc::Package::read(&docx("unsupported import")).unwrap();
        let mut xml=package.text("word/document.xml").unwrap();
        if !xml.contains("xmlns:w14=") {
            xml=xml.replacen("<w:document","<w:document xmlns:w14=\"http://schemas.microsoft.com/office/word/2010/wordml\"",1);
        }
        let marker="<w:p><w:r><w:rPr><w14:futureEffect/></w:rPr><w:t>unsupported</w:t></w:r></w:p>";
        assert!(xml.contains("</w:body>"));
        xml=xml.replace("</w:body>",&format!("{marker}</w:body>"));
        package.put("word/document.xml",xml.into_bytes(),Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"));
        package.write()
    }

    fn malformed_docx()->Vec<u8> {
        let mut package=pureoffice_opc::Package::read(&docx("malformed import")).unwrap();
        package.put("word/document.xml",b"<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>".to_vec(),Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"));
        let bytes=package.write();
        assert_eq!(pureoffice_opc::sniff(&bytes,""),pureoffice_opc::FileKind::Docx);
        bytes
    }

    fn active_id(office:&OfficeWindow)->Option<gpui::EntityId> {
        office.active.map(|ix|office.tabs[ix].view.view().entity_id())
    }

    const PASSWORD:&str="test-password";

    fn encrypted(fixtures:&Fixtures,name:&str,bytes:Vec<u8>)->PathBuf {
        fixtures.write(name,&crate::crypt::seal(bytes,Some(PASSWORD)))
    }

    fn submit_password(cx:&mut gpui::VisualTestContext,office:&gpui::Entity<OfficeWindow>) {
        cx.update(|_,app|office.update(app,|w,cx|{
            let field=w.unlock.as_ref().expect("password prompt").field.clone();
            field.update(cx,|field,cx|{field.set_text(PASSWORD,cx);cx.emit(crate::input::TextFieldEvent::Submit);});
        }));
        cx.run_until_parked();
    }

    fn assert_password_focus(cx:&mut gpui::VisualTestContext,office:&gpui::Entity<OfficeWindow>) {
        cx.update(|window,app|{
            window.draw(app).clear();
            let field=office.read(app).unlock.as_ref().expect("password prompt").field.clone();
            assert!(field.read(app).focus_handle(app).is_focused(window));
        });
    }

    #[gpui::test]
    fn failed_writer_open_preserves_dirty_tab_and_success_still_opens(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let unsupported_bytes=unsupported_docx();
        let unsupported_error=match crate::docx::import(&unsupported_bytes,&crate::docx::ImportOptions::default()) {Ok(_)=>panic!("fixture must be unsupported"),Err(error)=>error.to_string()};
        let unsupported=fixtures.write("unsupported.docx",&unsupported_bytes);
        let malformed=fixtures.write("malformed.docxxml",b"<document><broken>");
        let malformed_error=match crate::docxml::parse("<document><broken>") {Ok(_)=>panic!("fixture must be malformed"),Err(error)=>error.to_string()};
        let successful=fixtures.write("success.docx",&docx("successful import"));
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app| {
            office.update(app,|w,cx|w.new_doc(window,cx));
            window.draw(app).clear();
        });
        let original=cx.update(|_,app|office.read(app).tabs[0].view.view().downcast::<WriterView>().unwrap());
        cx.update(|_,app|original.update(app,|view,_|{
            view.core.doc=Document {blocks:vec![Block::text("dirty original")],..Default::default()};
            view.dirty_flag.set(true);
        }));
        let original_id=cx.update(|_,app|active_id(office.read(app)).unwrap());
        let original_focus=cx.update(|_,app|original.read(app).focus.clone());

        for (path,expected_error) in [(unsupported,unsupported_error),(malformed,malformed_error)] {
            cx.update(|window,app| {
                office.update(app,|w,cx|w.open_path(path,window,cx));
            });
            cx.run_until_parked();
            cx.update(|window,app| {
                window.draw(app).clear();
                let state=office.read(app);
                assert_eq!(state.tabs.len(),1);
                assert_eq!(state.active,Some(0));
                assert_eq!(active_id(state),Some(original_id));
                assert!(state.tabs[0].view.dirty(app));
                assert_eq!(state.toast.borrow().as_ref().map(|(message,_)|message.to_string()),Some(expected_error.clone()));
                assert!(original_focus.is_focused(window));
                assert_eq!(original.read(app).core.doc.blocks[0].text.text,"dirty original");
            });
        }

        cx.update(|window,app| {
            office.update(app,|w,cx|w.open_path(successful,window,cx));
        });
        cx.run_until_parked();
        cx.update(|window,app| {
            window.draw(app).clear();
            let state=office.read(app);
            assert_eq!(state.tabs.len(),2);
            assert_eq!(state.active,Some(1));
            assert_ne!(active_id(state),Some(original_id));
            assert!(state.tabs[0].view.dirty(app));
            assert_eq!(original.read(app).core.doc.blocks[0].text.text,"dirty original");
            let opened=state.tabs[1].view.view().downcast::<WriterView>().unwrap();
            assert!(opened.read(app).core.doc.blocks[0].text.text.contains("successful import"));
            assert!(opened.read(app).focus.is_focused(window));
            let recent=super::app_dir().join("recent.json");
            assert!(recent.is_file());
            if std::env::var_os("PURE_OFFICE_HOME").is_none() { assert!(recent.starts_with(std::env::temp_dir())); }
        });
    }

    #[gpui::test]
    fn failed_initial_writer_open_leaves_home_without_a_tab(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let unsupported_bytes=unsupported_docx();
        let expected_error=match crate::docx::import(&unsupported_bytes,&crate::docx::ImportOptions::default()) {Ok(_)=>panic!("fixture must be unsupported"),Err(error)=>error.to_string()};
        let unsupported=fixtures.write("unsupported.docx",&unsupported_bytes);
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let home_focus=cx.update(|_,app|office.read(app).focus.clone());
        cx.update(|window,app| {
            office.update(app,|w,cx|w.open_path(unsupported,window,cx));
        });
        cx.run_until_parked();
        cx.update(|window,app| {
            window.draw(app).clear();
            let state=office.read(app);
            assert!(state.tabs.is_empty());
            assert_eq!(state.active,None);
            assert_eq!(state.toast.borrow().as_ref().map(|(message,_)|message.to_string()),Some(expected_error.clone()));
            assert!(home_focus.is_focused(window));
        });
    }

    #[gpui::test]
    fn oversized_zip_open_preserves_dirty_tab_and_reports_input_limit(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let oversized=fixtures.sparse_zip_over_limit("oversized.docx");
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|{office.update(app,|w,cx|w.new_doc(window,cx));window.draw(app).clear();});
        let original=cx.update(|_,app|office.read(app).tabs[0].view.view().downcast::<WriterView>().unwrap());
        cx.update(|_,app|original.update(app,|view,_|{
            view.core.doc=Document {blocks:vec![Block::text("sentinel dirty document")],..Default::default()};
            view.dirty_flag.set(true);
        }));
        let (id,focus,recent_before)=cx.update(|_,app|(
            active_id(office.read(app)).unwrap(),
            original.read(app).focus.clone(),
            super::recent_docs(),
        ));
        let source_head={
            let mut file=std::fs::File::open(&oversized).unwrap();
            let mut head=[0;4];
            std::io::Read::read_exact(&mut file,&mut head).unwrap();
            head
        };
        let source_len=std::fs::metadata(&oversized).unwrap().len();
        cx.update(|window,app|{
            office.update(app,|w,cx|w.open_path(oversized.clone(),window,cx));
        });
        cx.run_until_parked();
        cx.update(|window,app| {
            window.draw(app).clear();
            let state=office.read(app);
            assert_eq!(state.tabs.len(),1);
            assert_eq!(state.active,Some(0));
            assert_eq!(active_id(state),Some(id));
            assert!(state.tabs[0].view.dirty(app));
            assert_eq!(original.read(app).core.doc.blocks[0].text.text,"sentinel dirty document");
            let message=state.toast.borrow().as_ref().map(|(message,_)|message.to_string()).unwrap_or_default();
            assert!(message.contains("InputBytes limit exceeded"),"unexpected ZIP-open error: {message}");
            assert!(focus.is_focused(window));
            let recent_after=super::recent_docs();
            assert!(recent_after.len()==recent_before.len() && recent_after.iter().zip(&recent_before).all(|(after,before)|after.path==before.path && after.opened==before.opened));
        });
        assert_eq!(std::fs::metadata(&oversized).unwrap().len(),source_len);
        let mut file=std::fs::File::open(&oversized).unwrap();
        let mut head=[0;4];
        std::io::Read::read_exact(&mut file,&mut head).unwrap();
        assert_eq!(head,source_head);
        std::io::Seek::seek(&mut file,std::io::SeekFrom::End(-4)).unwrap();
        let mut tail=[1;4];
        std::io::Read::read_exact(&mut file,&mut tail).unwrap();
        assert_eq!(tail,[0;4]);
    }

    #[gpui::test]
    fn queued_overlimit_zip_leaves_home_without_a_tab(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let oversized=fixtures.sparse_zip_over_limit("queued.docx");
        let recent_before=super::recent_docs();
        super::push_open(oversized.clone());
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let home_focus=cx.update(|_,app|office.read(app).focus.clone());
        cx.update(|window,app|{
            window.draw(app).clear();
            let state=office.read(app);
            assert!(state.tabs.is_empty());
            assert_eq!(state.active,None);
            let message=state.toast.borrow().as_ref().map(|(message,_)|message.to_string()).unwrap_or_default();
            assert!(message.contains("InputBytes limit exceeded"),"unexpected queued ZIP-open error: {message}");
            let recent_after=super::recent_docs();
            assert!(recent_after.len()==recent_before.len() && recent_after.iter().zip(&recent_before).all(|(after,before)|after.path==before.path && after.opened==before.opened));
            assert!(home_focus.is_focused(window));
        });
        assert_eq!(std::fs::metadata(&oversized).unwrap().len(),pureoffice_opc::ZipLimits::default().max_input_bytes+1);
        let mut file=std::fs::File::open(&oversized).unwrap();
        let mut head=[0;4];
        std::io::Read::read_exact(&mut file,&mut head).unwrap();
        assert_eq!(&head,b"PK\x03\x04");
    }

    #[gpui::test]
    fn zip_open_paths_and_prepare_io_errors_preserve_dirty_tab_and_output(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let xlsx=fixtures.sparse_zip_over_limit("oversized.xlsx");
        let pptx=fixtures.sparse_zip_over_limit("oversized.pptx");
        let missing=fixtures.0.join("missing.txt");
        let sentinel_bytes=b"preexisting output sentinel";
        let sentinel=fixtures.write("output-sentinel.bin",sentinel_bytes);
        let xlsx_before=sparse_marker(&xlsx);
        let pptx_before=sparse_marker(&pptx);
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|{office.update(app,|w,cx|w.new_doc(window,cx));window.draw(app).clear();});
        let original=cx.update(|_,app|office.read(app).tabs[0].view.view().downcast::<WriterView>().unwrap());
        cx.update(|_,app|original.update(app,|view,_|{
            view.core.doc=Document {blocks:vec![Block::text("batch failure dirty document")],..Default::default()};
            view.dirty_flag.set(true);
        }));
        let (id,focus,recent_before)=cx.update(|_,app|(
            active_id(office.read(app)).unwrap(),
            original.read(app).focus.clone(),
            super::recent_docs(),
        ));
        cx.update(|window,app|{
            office.update(app,|w,cx|w.open_paths(vec![xlsx.clone(),pptx.clone()],window,cx));
        });
        cx.run_until_parked();
        cx.update(|window,app| {
            window.draw(app).clear();
            let state=office.read(app);
            assert_eq!(state.tabs.len(),1);
            assert_eq!(state.active,Some(0));
            assert_eq!(active_id(state),Some(id));
            assert!(state.tabs[0].view.dirty(app));
            assert_eq!(original.read(app).core.doc.blocks[0].text.text,"batch failure dirty document");
            let message=state.toast.borrow().as_ref().map(|(message,_)|message.to_string()).unwrap_or_default();
            assert!(message.contains("InputBytes limit exceeded"),"unexpected batch ZIP-open error: {message}");
            assert!(focus.is_focused(window));
            let recent_after=super::recent_docs();
            assert!(recent_after.len()==recent_before.len() && recent_after.iter().zip(&recent_before).all(|(after,before)|after.path==before.path && after.opened==before.opened));
        });
        assert_eq!(sparse_marker(&xlsx),xlsx_before);
        assert_eq!(sparse_marker(&pptx),pptx_before);
        assert_eq!(std::fs::read(&sentinel).unwrap(),sentinel_bytes);

        let recent_before_io=super::recent_docs();
        let added=cx.update(|window,app|office.update(app,|w,cx|w.add_tab(DocOpen::File(missing.clone()),window,cx)));
        assert!(!added);
        cx.update(|window,app|{
            window.draw(app).clear();
            let state=office.read(app);
            assert_eq!(state.tabs.len(),1);
            assert_eq!(state.active,Some(0));
            assert_eq!(active_id(state),Some(id));
            assert!(state.tabs[0].view.dirty(app));
            assert_eq!(original.read(app).core.doc.blocks[0].text.text,"batch failure dirty document");
            let message=state.toast.borrow().as_ref().map(|(message,_)|message.to_string()).unwrap_or_default();
            assert!(!message.is_empty());
            assert!(!message.contains("InputBytes limit exceeded"));
            assert!(focus.is_focused(window));
            let recent_after=super::recent_docs();
            assert!(recent_after.len()==recent_before_io.len() && recent_after.iter().zip(&recent_before_io).all(|(after,before)|after.path==before.path && after.opened==before.opened));
        });
        assert!(!missing.exists());
        assert_eq!(std::fs::read(&sentinel).unwrap(),sentinel_bytes);
    }

    /// Every tile of the start page has the document it says it opens, page setup included.
    #[gpui::test]
    fn every_template_tile_opens_its_document(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        for t in super::templates() {
            assert!(super::template_xml(t.id).is_some(),"{}.xml",t.id);
            assert!(crate::assets::FILES.iter().any(|(name,_)|*name==format!("templates/{}.json",t.id)),"{}.json",t.id);
            cx.update(|window,app| { office.update(app,|w,cx|w.new_from_template(t.id,window,cx)); window.draw(app).clear(); });
            let blocks=cx.update(|_,app|office.read(app).active_writer_for_test().read(app).core.doc.blocks.len());
            assert_eq!(blocks>1,t.id!="blank","{}",t.id);
        }
        let text=cx.update(|window,app| { office.update(app,|w,cx|w.new_from_template("notice",window,cx)); office.read(app).active_writer_for_test().read(app).core.doc.blocks.iter().map(|b|b.text.text.clone()).collect::<String>() });
        assert!(text.contains("通知"),"{text}");
    }

    #[gpui::test]
    fn cmd_w_closes_writer_tab_when_writer_body_is_focused(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        cx.update(crate::office::bind_keys);
        cx.update(crate::writer::bind_keys);
        cx.update(crate::app::bind_keys);
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|{
            office.update(app,|w,cx|w.new_doc(window,cx));
            window.draw(app).clear();
        });
        let writer=cx.update(|_,app|office.read(app).active_writer_for_test());
        cx.update(|window,app|{
            let focus=writer.read(app).focus.clone();
            window.focus(&focus);
            window.draw(app).clear();
            assert!(writer.read(app).focus.is_focused(window));
            assert_eq!(office.read(app).tabs.len(),1);
        });
        cx.simulate_keystrokes("cmd-w");
        cx.update(|_,app|assert!(office.read(app).tabs.is_empty(),"⌘W must close the focused Writer tab"));
    }

    #[gpui::test]
    fn zip_open_paths_success_routes_writer_sheet_and_slides(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let writer_path=fixtures.write("routed.docx",&docx("writer route marker"));
        let mut workbook=pureoffice_sheet::Workbook::new("sheet route");
        workbook.model.set_user_input(0,1,1,"sheet route marker").unwrap();
        let sheet_path=fixtures.write("routed.xlsx",&workbook.save(pureoffice_opc::FileKind::Xlsx).unwrap());
        let mut presentation=pureoffice_slides::Presentation::new();
        presentation.slides[0].notes="slides route marker".into();
        presentation.slides[0].notes_dirty=true;
        let slides_path=fixtures.write("routed.pptx",&presentation.save_as(pureoffice_opc::FileKind::Pptx).unwrap());
        let recent_before=super::recent_docs();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|{
            office.update(app,|w,cx|w.open_paths(vec![writer_path.clone(),sheet_path.clone(),slides_path.clone()],window,cx));
        });
        cx.run_until_parked();
        cx.update(|window,app| {
            window.draw(app).clear();
        });
        cx.update(|_,app|{
            let state=office.read(app);
            assert_eq!(state.tabs.len(),3);
            assert_eq!(state.active,Some(2));
            assert_eq!(state.tabs[0].view.path(app),Some(writer_path.clone()));
            assert_eq!(state.tabs[1].view.path(app),Some(sheet_path.clone()));
            assert_eq!(state.tabs[2].view.path(app),Some(slides_path.clone()));
            let writer=state.tabs[0].view.view().downcast::<WriterView>().unwrap();
            assert_eq!(writer.read(app).core.doc.blocks[0].text.text,"writer route marker");
            let sheet=state.tabs[1].view.view().downcast::<crate::sheet::SheetView>().unwrap();
            assert_eq!(sheet.read(app).wb.model.get_model().get_cell_value_by_index(0,1,1).unwrap(),pureoffice_sheet::calc::cell::CellValue::String("sheet route marker".into()));
            let slides=state.tabs[2].view.view().downcast::<crate::slides::SlidesView>().unwrap();
            assert_eq!(slides.read(app).pres.slides[0].notes,"slides route marker");
            let recent=super::recent_docs();
            assert!(recent.len()>=recent_before.len());
            for path in [&writer_path,&sheet_path,&slides_path] { assert!(recent.iter().any(|item|&item.path==path)); }
        });
    }

    #[gpui::test]
    fn recent_same_second_rows_reopen_closed_workbook_on_single_click(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let hidden=fixtures.0.join(".hidden");std::fs::create_dir(&hidden).unwrap();
        let mut workbook=pureoffice_sheet::Workbook::new("Recent reopen");
        workbook.model.set_user_input(0,1,1,"Recent reopen marker").unwrap();
        let bytes=workbook.save(pureoffice_opc::FileKind::Xlsx).unwrap();
        let paths=["first.xlsx","closed.xlsx","third.xlsx","fourth.xlsx"].map(|name|hidden.join(name));
        for path in &paths {std::fs::write(path,&bytes).unwrap();}
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.simulate_resize(size(px(1280.),px(900.)));
        cx.update(|window,app|office.update(app,|w,cx|w.open_paths(paths.to_vec(),window,cx)));cx.run_until_parked();
        cx.update(|window,app|office.update(app,|w,cx|w.switch_tab(1,window,cx)));
        for order in [[0,1,2,3],[2,0,1,3]] {
            let closed_id=cx.update(|window,app|{
                let closed_id=office.update(app,|w,cx|{
                    let index=w.active.unwrap();assert_eq!(w.tabs[index].view.path(cx),Some(paths[1].clone()));
                    assert!(!w.tabs[index].view.dirty(cx));let id=w.tabs[index].view.view().entity_id();
                    w.close_tab(index,window,cx);
                    assert_eq!(w.tabs.len(),3);assert!(w.tabs.iter().all(|t|t.view.path(cx).as_ref()!=Some(&paths[1])));
                    w.show_home(cx);w.nav=super::HomeNav::Recent;
                    w.recent=order.iter().map(|&i|super::RecentDoc{path:paths[i].clone(),opened:1000}).collect();id
                });
                window.draw(app).clear();closed_id
            });
            let bounds=cx.debug_bounds("recent-row-closed.xlsx").expect("Recent workbook row should render");
            cx.simulate_mouse_move(bounds.center(),None::<gpui::MouseButton>,Modifiers::default());
            cx.simulate_click(bounds.center(),Modifiers::default());
            cx.update(|_,app|{
                let w=office.read(app);assert_eq!(w.tabs.len(),4,"a single Recent click must reopen the closed tab");
                let tab=&w.tabs[w.active.expect("Recent should navigate to the reopened workbook")];
                assert_eq!(tab.view.path(app),Some(paths[1].clone()));assert_ne!(tab.view.view().entity_id(),closed_id);
                let sheet=tab.view.view().downcast::<crate::sheet::SheetView>().unwrap();
                assert_eq!(sheet.read(app).wb.model.get_model().get_cell_value_by_index(0,1,1).unwrap(),pureoffice_sheet::calc::cell::CellValue::String("Recent reopen marker".into()));
                assert!(w.toast.borrow().is_none());
                for path in &paths {assert!(w.tabs.iter().any(|tab|tab.view.path(app).as_ref()==Some(path)));}
            });
        }
    }

    #[gpui::test]
    fn decrypted_import_failures_restore_dirty_tab_focus_and_keep_queued_prompt_focused(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let first=encrypted(&fixtures,"unsupported.docx",unsupported_docx());
        let second=encrypted(&fixtures,"malformed.docx",malformed_docx());
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|{office.update(app,|w,cx|w.new_doc(window,cx));window.draw(app).clear();});
        let original=cx.update(|_,app|office.read(app).tabs[0].view.view().downcast::<WriterView>().unwrap());
        let (id,focus,dirty,undo_doc)=cx.update(|_,app|{
            let id=active_id(office.read(app)).unwrap();
            let focus=original.read(app).focus.clone();
            original.update(app,|view,_|{
                view.core=crate::editor::core::Core::new(Document {blocks:vec![Block::text("seed")],..Default::default()});
                let block=view.core.doc.blocks[0].id;
                view.core.sel=crate::editor::core::Selection::caret(crate::editor::core::Pos::new(block,0));
                view.core.insert_text("dirty original");
                view.dirty_flag.set(true);
            });
            let dirty=original.read(app).core.doc.clone();
            let mut undone=original.read(app).core.clone();
            assert!(undone.undo());
            (id,focus,dirty,undone.doc)
        });
        cx.update(|window,app|{office.update(app,|w,cx|w.open_paths(vec![first.clone(),second.clone()],window,cx));window.draw(app).clear();});
        cx.run_until_parked();
        assert_password_focus(cx,&office);
        submit_password(cx,&office);
        assert_password_focus(cx,&office);
        cx.update(|_,app|{
            let state=office.read(app);
            assert_eq!(state.unlock.as_ref().unwrap().path,second);
            assert_eq!(state.tabs.len(),1);
            assert_eq!(state.active,Some(0));
            assert_eq!(active_id(state),Some(id));
            assert!(state.tabs[0].view.dirty(app));
            assert_eq!(original.read(app).core.doc,dirty);
        });
        submit_password(cx,&office);
        cx.update(|window,app|{
            window.draw(app).clear();
            let state=office.read(app);
            assert!(state.unlock.is_none());
            assert_eq!(state.tabs.len(),1);
            assert_eq!(state.active,Some(0));
            assert_eq!(active_id(state),Some(id));
            assert!(state.tabs[0].view.dirty(app));
            assert_eq!(original.read(app).core.doc,dirty);
            assert!(focus.is_focused(window));
            let mut undone=original.read(app).core.clone();
            assert!(undone.undo());
            assert_eq!(undone.doc,undo_doc);
            assert!(state.toast.borrow().is_some());
        });
    }

    #[gpui::test]
    fn decrypted_import_failure_without_tabs_returns_focus_to_home(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let bad=encrypted(&fixtures,"unsupported.docx",unsupported_docx());
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let home=cx.update(|_,app|office.read(app).focus.clone());
        cx.update(|window,app|{office.update(app,|w,cx|w.open_paths(vec![bad],window,cx));window.draw(app).clear();});
        cx.run_until_parked();
        assert_password_focus(cx,&office);
        submit_password(cx,&office);
        cx.update(|window,app|{
            window.draw(app).clear();
            let state=office.read(app);
            assert!(state.unlock.is_none());
            assert!(state.tabs.is_empty());
            assert_eq!(state.active,None);
            assert!(state.toast.borrow().is_some());
            assert!(home.is_focused(window));
        });
    }

    #[gpui::test]
    fn long_import_toast_wraps_scrolls_and_isolates_dirty_document(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.simulate_resize(size(px(1600.),px(1088.)));
        cx.update(|window,app|{office.update(app,|w,cx|w.new_doc(window,cx));window.draw(app).clear();});
        let original=cx.update(|_,app|office.read(app).tabs[0].view.view().downcast::<WriterView>().unwrap());
        let (id,focus,document,undo_doc)=cx.update(|_,app|{
            let id=active_id(office.read(app)).unwrap();
            let focus=original.read(app).focus.clone();
            let mut core=crate::editor::core::Core::new(Document {blocks:(0..96).map(|_|Block::text("Long scrollable document content for toast interaction testing." )).collect(),..Default::default()});
            let block=core.doc.blocks[0].id;
            core.sel=crate::editor::core::Selection::caret(crate::editor::core::Pos::new(block,0));
            core.insert_text("dirty original");
            let document=core.doc.clone();
            let mut undone=core.clone();
            assert!(undone.undo());
            let undo_doc=undone.doc;
            original.update(app,|view,_|{
                view.core=core;
                view.dirty_flag.set(true);
            });
            (id,focus,document,undo_doc)
        });
        cx.update(|window,app|window.draw(app).clear());
        let message="无法无损保留三段渐变艺术字 / Three-stop gradient WordArt cannot be represented without loss: unsupported preset, custom guide, or effect details must be refused. ".repeat(24);

        let page=cx.update(|_,app|original.read(app).scroll.bounds());
        cx.simulate_event(ScrollWheelEvent {position:point(page.left()+px(20.),page.top()+px(20.)),delta:ScrollDelta::Pixels(point(px(0.),px(-240.))),..Default::default()});
        cx.update(|window,app|window.draw(app).clear());
        assert!(cx.update(|_,app|original.read(app).scroll.offset().y)<px(0.),"document should scroll outside the toast");

        for (width,height,wide) in [(1600.,1088.,true),(480.,480.,false)] {
            cx.simulate_resize(size(px(width),px(height)));
            cx.update(|_,app|office.update(app,|w,cx|w.show_toast(message.clone().into(),cx)));
            cx.update(|window,app|window.draw(app).clear());
            let layer=cx.debug_bounds("office-toast-layer").expect("toast layer should render");
            let card=cx.debug_bounds("office-toast-card").expect("toast card should render");
            let scroll_view=cx.debug_bounds("office-toast-scroll").expect("toast scroll viewport should render");
            let body=cx.debug_bounds("office-toast-message").expect("toast message should render");
            assert!(layer.left()>=px(0.)&&layer.right()<=px(width),"toast layer escaped the window: {layer:?}");
            assert!(card.left()>=layer.left()&&card.right()<=layer.right()&&card.size.width<=px(720.),"toast card escaped its viewport: {card:?}");
            assert!(card.size.height<=px(160.),"toast should keep a bounded viewport: {card:?}");
            assert!(scroll_view.left()>=card.left()&&scroll_view.right()<=card.right()&&scroll_view.bottom()<=card.bottom(),"toast scroll viewport escaped its card");
            assert!(body.left()>=scroll_view.left()&&body.right()<=scroll_view.right(),"wrapped message escaped the toast scroll viewport: {body:?} / {scroll_view:?}");
            assert!(body.size.height>scroll_view.size.height,"long diagnostic should require scrolling: {body:?} / {scroll_view:?}");
            let (offset,max)=cx.update(|_,app|{
                let scroll=&office.read(app).toast_scroll;
                (scroll.offset(),scroll.max_offset())
            });
            assert_eq!(offset.y,px(0.),"new toast should start at its first line");
            assert!(max.height>px(0.),"long diagnostic should have vertical scroll range");

            if wide {
                let baseline=cx.update(|_,app|original.read(app).scroll.offset());
                cx.simulate_event(ScrollWheelEvent {position:scroll_view.center(),delta:ScrollDelta::Pixels(point(px(0.),px(500.))),..Default::default()});
                cx.update(|window,app|window.draw(app).clear());
                assert_eq!(cx.update(|_,app|office.read(app).toast_scroll.offset().y),px(0.),"wheel at toast top should remain clamped");
                assert_eq!(cx.update(|_,app|original.read(app).scroll.offset()),baseline,"toast top wheel reached the document");
            }
            cx.simulate_event(ScrollWheelEvent {position:scroll_view.center(),delta:ScrollDelta::Pixels(point(px(0.),px(-10000.))),..Default::default()});
            cx.update(|window,app|window.draw(app).clear());
            let bottom=cx.debug_bounds("office-toast-message").unwrap();
            assert!(bottom.bottom()<=scroll_view.bottom(),"last lines should be reachable inside the viewport: {bottom:?} / {scroll_view:?}");
            let bottom_offset=cx.update(|_,app|office.read(app).toast_scroll.offset().y);
            assert!(bottom_offset<px(0.),"long diagnostic should scroll to its last lines");
            if wide {
                let background=cx.update(|_,app|original.read(app).scroll.offset());
                cx.simulate_event(ScrollWheelEvent {position:scroll_view.center(),delta:ScrollDelta::Pixels(point(px(0.),px(-500.))),..Default::default()});
                cx.update(|window,app|window.draw(app).clear());
                assert_eq!(cx.update(|_,app|office.read(app).toast_scroll.offset().y),bottom_offset,"toast should clamp at its bottom");
                assert_eq!(cx.update(|_,app|original.read(app).scroll.offset()),background,"toast bottom wheel reached the document");
                cx.simulate_event(ScrollWheelEvent {position:scroll_view.center(),delta:ScrollDelta::Pixels(point(px(0.),px(10000.))),..Default::default()});
                cx.update(|window,app|window.draw(app).clear());
                assert_eq!(cx.update(|_,app|office.read(app).toast_scroll.offset().y),px(0.));
                assert_eq!(cx.update(|_,app|original.read(app).scroll.offset()),background,"toast scroll leaked to the document");

                let selection=cx.update(|_,app|original.read(app).core.sel);
                cx.simulate_click(scroll_view.center(),Modifiers::default());
                cx.update(|window,app|window.draw(app).clear());
                assert_eq!(cx.update(|_,app|original.read(app).core.sel),selection,"toast click reached the document");
                let outside=cx.update(|_,app|original.read(app).scroll.bounds().center());
                let shell_focus=cx.update(|_,app|office.read(app).focus.clone());
                cx.update(|window,_|window.focus(&shell_focus));
                cx.update(|window,_|assert!(!focus.is_focused(window),"test setup should move focus away from the document"));
                cx.simulate_click(outside,Modifiers::default());
                cx.update(|window,app|{window.draw(app).clear();assert!(focus.is_focused(window),"document click outside the toast should remain active");});
            }
            cx.update(|window,app|{
                let state=office.read(app);
                assert_eq!(state.tabs.len(),1);
                assert_eq!(state.active,Some(0));
                assert_eq!(active_id(state),Some(id));
                assert!(state.tabs[0].view.dirty(app));
                assert_eq!(original.read(app).core.doc,document);
                let mut history=original.read(app).core.clone();
                assert!(history.undo());
                assert_eq!(history.doc,undo_doc);
                assert!(focus.is_focused(window),"toast must not steal editor focus");
            });
        }
    }

    #[gpui::test]
    fn toast_timeout_hover_replacement_and_close_preserve_editor_focus(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap();
        let _settings=crate::settings::test_preferences_guard();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.simulate_resize(size(px(1600.),px(1088.)));
        cx.update(|window,app|{office.update(app,|w,cx|w.new_doc(window,cx));window.draw(app).clear();});
        let original=cx.update(|_,app|office.read(app).tabs[0].view.view().downcast::<WriterView>().unwrap());
        let (id,focus,document,undo_doc)=cx.update(|_,app|{
            let id=active_id(office.read(app)).unwrap();
            let focus=original.read(app).focus.clone();
            original.update(app,|view,_|{
                view.core=crate::editor::core::Core::new(Document {blocks:vec![Block::text("seed")],..Default::default()});
                let block=view.core.doc.blocks[0].id;
                view.core.sel=crate::editor::core::Selection::caret(crate::editor::core::Pos::new(block,0));
                view.core.insert_text("dirty toast owner");
                view.dirty_flag.set(true);
            });
            let document=original.read(app).core.doc.clone();
            let mut history=original.read(app).core.clone();
            assert!(history.undo());
            (id,focus,document,history.doc)
        });

        cx.update(|_,app|office.update(app,|w,cx|w.show_toast("ordinary message".into(),cx)));
        let ordinary=cx.update(|_,app|office.read(app).toast_generation);
        cx.update(|_,app|office.update(app,|w,cx|{
            w.toast.borrow_mut().as_mut().unwrap().1=Instant::now()-TOAST_DURATION-Duration::from_secs(1);
            w.expire_toast(ordinary,cx);
        }));
        assert!(cx.update(|_,app|office.read(app).toast.borrow().is_none()),"ordinary toast should auto-expire");
        cx.update(|_,app|office.update(app,|w,cx|w.show_toast("".into(),cx)));
        let empty=cx.update(|_,app|office.read(app).toast_generation);
        cx.update(|_,app|office.update(app,|w,cx|{
            w.toast.borrow_mut().as_mut().unwrap().1=Instant::now()-TOAST_DURATION-Duration::from_secs(1);
            w.expire_toast(empty,cx);
        }));
        assert!(cx.update(|_,app|office.read(app).toast.borrow().is_none()),"empty toast should also be bounded");

        let long="请阅读完整拒绝原因 / Read the complete refusal reason: unsupported WordArt semantics cannot be represented losslessly. ".repeat(16);
        cx.update(|_,app|office.update(app,|w,cx|w.show_toast(long.into(),cx)));
        cx.update(|window,app|window.draw(app).clear());
        let card=cx.debug_bounds("office-toast-card").unwrap();
        cx.simulate_mouse_move(card.center(),None::<gpui::MouseButton>,Modifiers::default());
        cx.update(|window,app|window.draw(app).clear());
        let hovered_generation=cx.update(|_,app|{let w=office.read(app);assert!(w.toast_hovered);w.toast_generation});
        cx.update(|_,app|office.update(app,|w,cx|{
            w.toast.borrow_mut().as_mut().unwrap().1=Instant::now()-TOAST_DURATION-Duration::from_secs(1);
            w.expire_toast(hovered_generation,cx);
        }));
        assert!(cx.update(|_,app|office.read(app).toast.borrow().is_some()),"hovering must pause toast expiration");
        let scroll=cx.debug_bounds("office-toast-scroll").unwrap();
        cx.simulate_event(ScrollWheelEvent {position:scroll.center(),delta:ScrollDelta::Pixels(point(px(0.),px(-300.))),..Default::default()});
        cx.update(|window,app|window.draw(app).clear());
        assert!(cx.update(|_,app|{let w=office.read(app);w.toast_hovered&&w.toast.borrow().is_some()}),"reading/scrolling should keep the toast visible");
        cx.simulate_mouse_move(point(px(8.),px(8.)),None::<gpui::MouseButton>,Modifiers::default());
        cx.update(|window,app|window.draw(app).clear());
        let resumed_generation=cx.update(|_,app|{
            let w=office.read(app);
            assert!(!w.toast_hovered);
            assert!(w.toast.borrow().as_ref().unwrap().1.elapsed()<TOAST_DURATION);
            w.toast_generation
        });
        cx.update(|_,app|office.update(app,|w,cx|{
            w.toast.borrow_mut().as_mut().unwrap().1=Instant::now()-TOAST_DURATION-Duration::from_secs(1);
            w.expire_toast(resumed_generation,cx);
        }));
        assert!(cx.update(|_,app|office.read(app).toast.borrow().is_none()),"timeout should resume after leaving the card");

        cx.update(|_,app|office.update(app,|w,cx|w.show_toast("replaced message".into(),cx)));
        let stale_generation=cx.update(|_,app|office.read(app).toast_generation);
        cx.update(|_,app|office.update(app,|w,cx|w.show_toast("replacement message".into(),cx)));
        let replacement_generation=cx.update(|_,app|office.read(app).toast_generation);
        cx.update(|_,app|office.update(app,|w,cx|{
            w.toast.borrow_mut().as_mut().unwrap().1=Instant::now()-TOAST_DURATION-Duration::from_secs(1);
            w.expire_toast(stale_generation,cx);
        }));
        assert_eq!(cx.update(|_,app|office.read(app).toast.borrow().as_ref().unwrap().0.to_string()),"replacement message","stale timeout must not clear a replacement toast");
        cx.update(|_,app|office.update(app,|w,cx|w.expire_toast(replacement_generation,cx)));
        assert!(cx.update(|_,app|office.read(app).toast.borrow().is_none()));

        cx.update(|_,app|office.update(app,|w,cx|w.show_toast("close me".into(),cx)));
        cx.update(|window,app|window.draw(app).clear());
        let close=cx.debug_bounds("office-toast-close").expect("close control should be visible");
        let closing_generation=cx.update(|_,app|office.read(app).toast_generation);
        cx.simulate_click(close.center(),Modifiers::default());
        cx.update(|window,app|window.draw(app).clear());
        cx.update(|_,app|office.update(app,|w,cx|w.expire_toast(closing_generation,cx)));
        cx.update(|window,app|{
            let state=office.read(app);
            assert!(state.toast.borrow().is_none(),"close should remove the toast");
            assert_eq!(state.tabs.len(),1);
            assert_eq!(state.active,Some(0));
            assert_eq!(active_id(state),Some(id));
            assert!(state.tabs[0].view.dirty(app));
            assert_eq!(original.read(app).core.doc,document);
            let mut history=original.read(app).core.clone();
            assert!(history.undo());
            assert_eq!(history.doc,undo_doc);
            assert!(focus.is_focused(window),"closing the toast must preserve editor focus");
        });
    }

    #[derive(Debug,PartialEq)]
    struct ReadOnlyState {
        document: Document,
        page: crate::page::PageSetup,
        undo_history: Vec<Document>,
        redo_history: Vec<Document>,
        source: Option<Vec<u8>>,
        dirty: bool,
    }

    fn read_only_state(writer:&Entity<WriterView>,app:&App)->ReadOnlyState {
        let view=writer.read(app);
        let mut history=view.core.clone();
        let mut undo_history=Vec::new();
        while history.undo() { undo_history.push(history.doc.clone()); }
        let mut history=view.core.clone();
        let mut redo_history=Vec::new();
        while history.redo() { redo_history.push(history.doc.clone()); }
        ReadOnlyState {
            document:view.core.doc.clone(),
            page:view.page_setup().clone(),
            undo_history,
            redo_history,
            source:view.source_package.as_ref().map(|p|p.write()),
            dirty:view.dirty(app),
        }
    }

    fn active_writer(office:&Entity<OfficeWindow>,app:&App)->Entity<WriterView> {
        let office=office.read(app);
        let ix=office.active.expect("Writer tab should be active");
        office.tabs[ix].view.view().downcast::<WriterView>().expect("active tab should be WriterView")
    }

    fn fit_zoom_pct(writer:&Entity<WriterView>,viewport:gpui::Size<gpui::Pixels>,app:&App)->u32 {
        let view=writer.read(app);
        let pane=(f32::from(viewport.width),f32::from(viewport.height)-crate::ribbon::TOTAL_H-36.-26.);
        (crate::writer::render::fit_page(pane,view.page_setup().size_px())*100.).round() as u32
    }

    fn writer_backup(document:&Document,page:&crate::page::PageSetup)->BackupMeta {
        let meta=BackupMeta {
            id:uuid::Uuid::new_v4().to_string(),
            title:"fit shell sync test".into(),
            path:None,
            saved_at:0,
            kind:"writer-recovery".into(),
        };
        let bytes=pureoffice_core::recovery::writer_snapshot(document,page,None).expect("writer recovery snapshot");
        pureoffice_core::recovery::write(&super::recovery_dir(),&meta,&bytes).unwrap();
        meta
    }

    fn shell_zoom_samples(office:&Entity<OfficeWindow>,cx:&mut VisualTestContext)->Vec<u32> {
        cx.update(|_,app|office.read(app).shell_zoom_samples.borrow().iter().map(|s|s.0).collect())
    }

    fn begin_zoom_transition(office:&OfficeWindow) {
        office.shell_zoom_samples.borrow_mut().clear();
        office.shell_zoom_budget.set(Some(4));
        office.shell_zoom_events.set(0);
    }

    fn open_fit_fixture(office:&Entity<OfficeWindow>,cx:&mut VisualTestContext,path:PathBuf)->(Entity<WriterView>,ReadOnlyState) {
        cx.update(|window,app|{
            office.update(app,|office,cx|{
                begin_zoom_transition(office);
                // Read already: this is about the frames after that.
                assert!(office.add_tab(DocOpen::File(path),window,cx));
            });
            let writer=active_writer(office,app);
            let baseline=read_only_state(&writer,app);
            (writer,baseline)
        })
    }

    fn pump_invalidated_frames(
        cx:&mut VisualTestContext,
        office:&Entity<OfficeWindow>,
        writer:&Entity<WriterView>,
        baseline:&ReadOnlyState,
        expected_events:usize,
    )->(u32,usize) {
        let mut frames=0;
        loop {
            cx.run_until_parked();
            let needs_before=cx.update(|window,_|window.needs_draw());
            if !needs_before { break; }
            assert!(frames<4,"fit-to-shell status did not converge within four synthetic frames");
            cx.update(|window,app|{
                assert!(window.needs_draw());
                window.draw(app).clear();
            });
            cx.run_until_parked();
            let (shell,effective,viewport,needs_after,samples_after,state)=cx.update(|window,app|{
                let office=office.read(app);
                let samples=office.shell_zoom_samples.borrow();
                let shell=samples.last().expect("fluent status should sample the drawn shell zoom").0;
                let samples_after=samples.len();
                let view=writer.read(app);
                (shell,view.zoom_used(),window.viewport_size(),window.needs_draw(),samples_after,read_only_state(writer,app))
            });
            assert!(samples_after<=4,"synthetic sample budget");
            assert_eq!(&state,baseline,"zoom/status synchronization must not modify document state");
            eprintln!("GPUI_TEST_SYNTHETIC_OUTER_DRAW frame={} label={} effective_zoom_used={:.6} viewport={:?} needs_after={}",frames+1,shell,effective,viewport,needs_after);
            frames+=1;
        }
        let settled_samples=shell_zoom_samples(office,cx).len();
        assert!(settled_samples>0,"actual Fluent label must have been sampled");
        assert!(settled_samples<=4,"automatic and outer draws share the transition budget");
        cx.update(|window,app|{
            let samples:Vec<_>=office.read(app).shell_zoom_samples.borrow().iter().map(|s|s.0).collect();
            let effective=writer.read(app).zoom_pct(app);
            eprintln!("GPUI_TEST_SYNTHETIC_SETTLED labels={:?} current_effective_zoom_pct={} viewport={:?} needs_draw={}",samples,effective,window.viewport_size(),window.needs_draw());
            assert!(!window.needs_draw());
            assert_eq!(&read_only_state(writer,app),baseline,"automatic frames must preserve baseline");
        });
        for park in 1..=3 {
            cx.run_until_parked();
            let (needs,samples)=cx.update(|window,app|(
                window.needs_draw(),office.read(app).shell_zoom_samples.borrow().len()
            ));
            eprintln!("GPUI_TEST_SYNTHETIC_PARK round={} needs_draw={} shell_samples={}",park,needs,samples);
            assert!(!needs,"settled status should not leave a redraw pending");
            assert_eq!(samples,settled_samples,"parked executor must not add shell status samples");
            assert_eq!(&cx.update(|_,app|read_only_state(writer,app)),baseline);
        }
        let shell=shell_zoom_samples(office,cx).last().copied().expect("settled shell status sample");
        let (effective,events)=cx.update(|_,app|(writer.read(app).zoom_pct(app),office.read(app).shell_zoom_events.get()));
        eprintln!("GPUI_TEST_SYNTHETIC_SYNC events={} samples={} expected_events={}",events,settled_samples,expected_events);
        assert_eq!(events,expected_events,"emit only when effective scale changes");
        assert_eq!(settled_samples,expected_events+1,"one primary draw and at most one shell synchronization draw");
        assert_eq!(shell,effective,"actual label must match the settled effective getter");
        (shell,settled_samples)
    }

    #[gpui::test]
    fn fit_shell_sync_restore_backup_uses_effective_fit_status(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let _settings=crate::settings::test_preferences_guard();
        let document=Document {blocks:vec![Block::text("restored fit status")],..Default::default()};
        let page=crate::page::PageSetup::default();
        let meta=writer_backup(&document,&page);
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let (writer,baseline)=cx.update(|window,app|{
            office.update(app,|office,cx|{
                begin_zoom_transition(office);
                office.restore_backup(&meta,window,cx);
            });
            let writer=active_writer(&office,app);
            let baseline=read_only_state(&writer,app);
            eprintln!("RESTORE_BASELINE before_effect_flush dirty={} source_present={} undo_states={}",baseline.dirty,baseline.source.is_some(),baseline.undo_history.len());
            (writer,baseline)
        });
        assert!(baseline.dirty,"restored Writer contract starts dirty");
        let expected=cx.update(|window,app|fit_zoom_pct(&writer,window.viewport_size(),app));
        let (shell,_frames)=pump_invalidated_frames(cx,&office,&writer,&baseline,1);
        assert_eq!(shell,expected,"first Restore shell status should settle to viewport fit");
    }

    #[gpui::test]
    fn fit_shell_sync_first_file_open_in_new_window_uses_effective_fit(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let path=fixtures.write("first-open.docx",&docx("first open fit status"));
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let (writer,baseline)=open_fit_fixture(&office,cx,path);
        let expected=cx.update(|window,app|fit_zoom_pct(&writer,window.viewport_size(),app));
        let (shell,_frames)=pump_invalidated_frames(cx,&office,&writer,&baseline,1);
        assert_eq!(shell,expected,"first file-open shell status should settle to viewport fit");
    }

    #[gpui::test]
    fn fit_shell_sync_updates_after_platform_resize_without_document_changes(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let path=fixtures.write("fit-resize.docx",&docx("fit resize status"));
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let (writer,baseline)=open_fit_fixture(&office,cx,path);
        let (_initial,_initial_frames)=pump_invalidated_frames(cx,&office,&writer,&baseline,1);
        let before=cx.update(|window,app|fit_zoom_pct(&writer,window.viewport_size(),app));
        cx.update(|_,app|begin_zoom_transition(office.read(app)));
        cx.simulate_resize(size(px(720.),px(680.)));
        cx.run_until_parked();
        let after=cx.update(|window,app|fit_zoom_pct(&writer,window.viewport_size(),app));
        assert_ne!(before,after,"resize fixture must change the fit percentage");
        let (shell,_frames)=pump_invalidated_frames(cx,&office,&writer,&baseline,1);
        assert_eq!(shell,after,"resize shell status should settle to the new viewport fit");
    }

    #[gpui::test]
    fn fit_shell_sync_manual_zoom_survives_resize_without_document_changes(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let _settings=crate::settings::test_preferences_guard();
        let fixtures=Fixtures::new();
        let path=fixtures.write("manual-zoom.docx",&docx("manual zoom status"));
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let (writer,baseline)=open_fit_fixture(&office,cx,path);
        let _initial=pump_invalidated_frames(cx,&office,&writer,&baseline,1);
        cx.update(|window,app|office.update(app,|office,cx|{
            begin_zoom_transition(office);
            office.command_active(DocCommand::ZoomIn,window,cx);
        }));
        assert_eq!(cx.update(|_,app|read_only_state(&writer,app)),baseline,"manual zoom command must remain view-only");
        let manual_zoom=cx.update(|_,app|writer.read(app).zoom);
        assert!(manual_zoom>0.,"ZoomIn should leave fit mode");
        let expected=(manual_zoom*100.).round() as u32;
        let (shell,_frames)=pump_invalidated_frames(cx,&office,&writer,&baseline,1);
        assert_eq!(shell,expected,"manual zoom shell status should settle to the selected logical zoom");
        cx.update(|_,app|begin_zoom_transition(office.read(app)));
        cx.simulate_resize(size(px(720.),px(680.)));
        cx.run_until_parked();
        let (logical_zoom,actual_state)=cx.update(|_,app|(writer.read(app).zoom,read_only_state(&writer,app)));
        assert_eq!(logical_zoom,manual_zoom,"resize must preserve manual logical zoom");
        assert_eq!(actual_state,baseline,"manual zoom resize must not change document state");
        let (shell,_frames)=pump_invalidated_frames(cx,&office,&writer,&baseline,0);
        assert_eq!(shell,expected,"manual zoom label should remain stable across viewport resize");
    }
}

#[cfg(test)]
mod quit_guard_tests {
    use super::{aggregate_quit_prompt,app_quit_decision,quit_menu_item,quit_save_retry_notice,window_close_decision,QuitGuardDecision};

    #[test]
    fn app_quit_requires_resolution_for_dirty_documents_in_every_office_window() {
        assert_eq!(app_quit_decision(0,true,false),QuitGuardDecision::Allow);
        assert_eq!(app_quit_decision(1,true,false),QuitGuardDecision::Confirm);
        assert_eq!(app_quit_decision(2,true,false),QuitGuardDecision::Confirm);
        assert_eq!(app_quit_decision(2,false,false),QuitGuardDecision::Block);
    }

    #[test]
    fn explicit_discard_and_native_close_keep_their_distinct_policies() {
        assert_eq!(app_quit_decision(2,true,true),QuitGuardDecision::Allow);
        assert_eq!(app_quit_decision(2,false,true),QuitGuardDecision::Block);
        assert_eq!(window_close_decision(false,true),QuitGuardDecision::Allow);
        assert_eq!(window_close_decision(true,true),QuitGuardDecision::Confirm);
        assert_eq!(window_close_decision(false,false),QuitGuardDecision::Block);
    }

    #[test]
    fn quit_prompt_aggregates_dirty_titles_and_sensitive_state_across_windows() {
        let (titles,sensitive)=aggregate_quit_prompt([
            (vec!["one.docx".into()],false),
            (vec!["two.xlsx".into(),"three.pptx".into()],true),
        ]);
        assert_eq!(titles,vec!["one.docx".to_string(),"two.xlsx".to_string(),"three.pptx".to_string()]);
        assert!(sensitive);
    }

    #[test]
    fn save_all_retry_notice_matches_recovery_policy() {
        assert_eq!(quit_save_retry_notice(true).1,"Finish saving before quitting; protected changes have no recovery copy");
        assert_eq!(quit_save_retry_notice(false).1,"Finish saving before quitting; recovery copies were retained");
    }

    #[test]
    fn application_menu_uses_the_global_quit_action() {
        let gpui::MenuItem::Action{action,..}=quit_menu_item() else { panic!("quit menu item must dispatch an action"); };
        assert!(action.as_any().is::<crate::app::Quit>());
    }
}

#[cfg(test)]
mod modal_chrome_tests {
    use super::{OfficeWindow,TRAFFIC_GAP,chrome::TITLE_H};
    use crate::ui::take_painted_tips;
    use crate::writer::WriterView;
    use gpui::{Entity,Modifiers,Pixels,Point,TestAppContext,VisualTestContext,point,px};
    use std::time::Duration;

    static TEST_LOCK:std::sync::Mutex<()>=std::sync::Mutex::new(());

    fn draw(cx:&mut VisualTestContext) { cx.update(|window,app|window.draw(app).clear()); }

    fn click(cx:&mut VisualTestContext,at:Point<Pixels>) { cx.simulate_click(at,Modifiers::default()); draw(cx); }

    /// Rests the pointer on `at` past the tooltip delay, then draws.
    fn hover(cx:&mut VisualTestContext,at:Point<Pixels>) {
        cx.simulate_mouse_move(at,None,Modifiers::default());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        draw(cx);
    }

    /// A Writer tab whose text is selected, so 加粗 changes the document.
    fn writer(office:&Entity<OfficeWindow>,cx:&mut VisualTestContext)->Entity<WriterView> {
        cx.update(|window,app|office.update(app,|w,cx|w.new_doc(window,cx)));
        let writer=cx.update(|_,app|office.read(app).active_writer_for_test());
        cx.update(|window,app|writer.update(app,|v,cx|{v.core.insert_text("modal chrome");v.select_all(cx);window.focus(&v.focus);}));
        draw(cx);
        writer
    }

    fn generation(writer:&Entity<WriterView>,cx:&mut VisualTestContext)->u64 { cx.update(|_,app|writer.read(app).core.generation) }

    #[gpui::test]
    fn document_dialog_shields_ribbon_tabs_and_status_bar(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let _settings=crate::settings::test_preferences_guard();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let writer=writer(&office,cx);
        let bold=cx.debug_bounds("rb-b").expect("加粗").center();
        let home=point(px(TRAFFIC_GAP+12.),px(TITLE_H/2.));
        cx.update(|window,app|writer.update(app,|v,cx|v.open_font_dialog(window,cx)));
        draw(cx);
        let title=cx.debug_bounds("title-modal-shield").expect("title bar shield");
        assert!(title.contains(&home)&&title.size.height==px(TITLE_H));
        assert!(cx.debug_bounds("ribbon-modal-shield").expect("Ribbon shield").contains(&bold));
        assert_eq!(cx.debug_bounds("status-modal-shield").expect("status bar shield").bottom(),cx.update(|window,_|window.viewport_size().height));
        let (focused,before)=(cx.update(|window,app|window.focused(app)),generation(&writer,cx));
        // 加粗 under the dialog, then the 首页 tab: neither runs, the dialog keeps focus.
        click(cx,bold);
        click(cx,home);
        cx.update(|window,app|{
            assert_eq!(writer.read(app).core.generation,before,"a Ribbon command ran under the dialog");
            assert_eq!(office.read(app).active,Some(0),"the document tab switched under the dialog");
            assert!(writer.read(app).dialogs.read(app).active.is_some());
            assert_eq!(window.focused(app),focused,"the dialog lost focus");
        });
        // Closed: the same clicks reach 加粗 and the 首页 tab again.
        cx.update(|window,app|writer.update(app,|v,cx|v.dialogs.update(cx,|d,cx|d.cancel(window,cx))));
        draw(cx);
        click(cx,bold);
        assert_ne!(generation(&writer,cx),before);
        click(cx,home);
        assert_eq!(cx.update(|_,app|office.read(app).active),None);
    }

    #[gpui::test]
    fn covered_ribbon_tooltip_hides_and_tab_tooltip_uses_shell_bubble(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let _settings=crate::settings::test_preferences_guard();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        let writer=writer(&office,cx);
        let bold=cx.debug_bounds("rb-b").expect("加粗").center();
        // The document tab's tooltip is the shell's opaque bubble.
        take_painted_tips();
        hover(cx,point(px(TRAFFIC_GAP+100.),px(TITLE_H/2.)));
        let title=cx.update(|_,app|office.read(app).tabs[0].view.title(app));
        assert!(take_painted_tips().iter().any(|tip|tip.starts_with(title.as_ref())),"no shell tooltip for the tab {title}");
        // A Ribbon tooltip goes as soon as a dialog, the 关于 card or the print preview covers it.
        let covers:[(&str,fn(&mut OfficeWindow,&Entity<WriterView>,&mut gpui::Window,&mut gpui::Context<OfficeWindow>));3]=[
            ("dialog",|_,writer,window,cx|writer.update(cx,|v,cx|v.open_font_dialog(window,cx))),
            ("about card",|w,_,_,cx|{w.about=true;cx.notify();}),
            ("print preview",|w,_,window,cx|w.open_print_preview(window,cx)),
        ];
        for (what,cover) in covers {
            hover(cx,point(bold.x,bold.y+px(40.)));
            hover(cx,bold);
            assert!(!take_painted_tips().is_empty(),"no Ribbon tooltip before the {what}");
            let before=generation(&writer,cx);
            cx.update(|window,app|office.update(app,|w,cx|cover(w,&writer,window,cx)));
            draw(cx);
            draw(cx);
            assert!(take_painted_tips().is_empty(),"the Ribbon tooltip stayed over the {what}");
            click(cx,bold);
            assert_eq!(generation(&writer,cx),before,"加粗 ran through the {what}");
            cx.update(|window,app|office.update(app,|w,cx|{
                w.about=false;w.preview=None;
                writer.update(cx,|v,cx|v.dialogs.update(cx,|d,cx|if d.active.is_some() {d.cancel(window,cx)}));
                cx.notify();
            }));
            draw(cx);
        }
    }

    #[gpui::test]
    fn slide_show_drops_the_ribbon_tooltip_under_it(cx:&mut TestAppContext) {
        let _serial=TEST_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let _settings=crate::settings::test_preferences_guard();
        let (office,cx)=cx.add_window_view(OfficeWindow::new);
        cx.update(|window,app|office.update(app,|w,cx|w.new_of(pureoffice_opc::Family::Slides,window,cx)));
        draw(cx);
        let slides=cx.update(|_,app|{let w=office.read(app);w.tabs[w.active.unwrap()].view.view().downcast::<crate::slides::SlidesView>().unwrap()});
        let new_slide=cx.debug_bounds("sl-new").expect("新建幻灯片").center();
        take_painted_tips();
        hover(cx,new_slide);
        assert!(!take_painted_tips().is_empty(),"no Ribbon tooltip before the show");
        cx.update(|window,app|slides.update(app,|v,cx|v.start_show(0,window,cx)));
        draw(cx);
        draw(cx);
        assert!(take_painted_tips().is_empty(),"the Ribbon tooltip stayed over the slide show");
        let count=cx.update(|_,app|slides.read(app).pres.slides.len());
        cx.simulate_click(new_slide,Modifiers::default());
        draw(cx);
        assert_eq!(cx.update(|_,app|slides.read(app).pres.slides.len()),count,"新建幻灯片 ran under the show");
    }
}
