//! On-disk library: one DocxXML file per document plus a small JSON index
//! (pinned flag, timestamps) under `~/Documents/PureOffice`.

use crate::docxml;
use crate::model::Document;
use anyhow::{Context, Result};
use std::io::Write;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use crate::time::now;
use std::time::UNIX_EPOCH;
#[path = "file_history.rs"] mod file_history;
pub use file_history::{FileState, FileDelta, FileChanges};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_order: Option<u64>,
    pub created: u64,
    pub modified: u64,
    #[serde(default)]
    pub pinned: bool,
    /// Last time the document was opened, for 最近访问.
    #[serde(default)]
    pub opened: u64,
    /// 页宽设置, remembered per document.
    #[serde(default, skip_serializing_if = "PageWidth::is_standard")]
    pub width: PageWidth,
    /// Catalogue visibility is remembered independently of document headings.
    #[serde(default = "catalogue_closed_default")]
    pub catalogue_closed: bool,
    /// 父文档: the page this one hangs under in the 我的文档库 tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Position among its siblings (milliseconds of the last move); 0 falls
    /// back to `created`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: u64,
    /// 收藏时间 (0: not starred).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub starred: u64,
    /// 阅读模式, remembered per document like the page width.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reading: bool,
    /// The 文档信息 row under the title.
    #[serde(default, skip_serializing_if = "InfoRow::is_default")]
    pub info: InfoRow,
    /// 隐藏引用列表 (the "…" menu's 显示引用列表 switch off).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refs_hidden: bool,
    /// 页面设置 (paper, margins, header/footer): the writer's page geometry.
    /// Stored next to `width` rather than in DocxXML — it is a property of the
    /// page, not of the block tree, and old builds simply ignore it.
    #[serde(default, skip_serializing_if = "crate::page::PageSetup::is_word_default")]
    pub page: crate::page::PageSetup,
}

fn catalogue_closed_default() -> bool { true }

impl Default for Meta {
    fn default() -> Self {
        Self {
            folder: None, root_order: None, created: 0, modified: 0, pinned: false, opened: 0,
            width: PageWidth::default(), catalogue_closed: true,
            parent: None, order: 0, starred: 0, reading: false,
            info: InfoRow::default(), refs_hidden: false,
            page: Default::default(),
        }
    }
}

/// The 文档信息 row under the title: which items it shows (选择要展示的文档信息)
/// and whether it is hidden altogether (隐藏文档信息).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InfoRow {
    pub hidden: bool,
    pub created: bool,
    pub modified: bool,
}

impl Default for InfoRow {
    fn default() -> Self {
        InfoRow { hidden: false, created: false, modified: true }
    }
}

impl InfoRow {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Meta {
    /// Where a page or folder sits among its siblings: the sidebar's order, the
    /// numbers a drop writes and Home's manual order all use it. Those never
    /// placed by hand come first, most recently changed first; then the placed
    /// ones in their order. Callers break remaining ties by id.
    pub fn place(&self) -> (bool, u64, std::cmp::Reverse<u64>) {
        let placed = if self.parent.is_none() { self.root_order.unwrap_or(0) } else { self.order };
        (placed > 0, placed, std::cmp::Reverse(self.modified))
    }
}

/// Three page widths: 默认 (820px column), 较宽 (1020px), 全宽.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageWidth {
    #[default]
    Standard,
    Wide,
    Full,
}

impl PageWidth {
    fn is_standard(&self) -> bool {
        *self == PageWidth::Standard
    }

    /// Max width of the content column; `None` fills the page.
    pub fn max(self) -> Option<f32> {
        match self {
            PageWidth::Standard => Some(820.),
            PageWidth::Wide => Some(1020.),
            PageWidth::Full => None,
        }
    }
}

/// Window-level UI state kept next to the library (`settings.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_note_size: Option<[f32; 2]>,
    /// Dragged sidebar width; `None` is the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f32>,
    /// 隐藏引用列表's 不再提示.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refs_hide_no_ask: bool,
    /// 主页: list instead of grid, and the sort order ("visited" …).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub home_list: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_sort: Option<String>,
    #[serde(default)]
    pub home_folders_first: bool,
    #[serde(default)]
    pub home_manual_initialized: bool,
    /// Main window size, remembered like the quick note window's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_size: Option<[f32; 2]>,
    /// It was maximized; `window_size` is what it goes back to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub window_maximized: bool,
}

/// A document in the 回收站, as kept in `trash/index.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trashed {
    pub meta: Meta,
    pub deleted: u64,
    /// The page whose deletion took this one along (`None`: deleted itself).
    /// Such pages are listed, restored and purged with that page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// A row of the 回收站 page: a deleted page and how many went with it.
#[derive(Clone, Debug)]
pub struct TrashEntry {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub deleted: u64,
    /// Where it was: its parent page, `None` for the top of 我的文档库.
    pub parent: Option<String>,
}

/// The 回收站 is emptied after 30 days.
pub const TRASH_DAYS: u64 = 30;

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub meta: Meta,
    pub title: String,
    /// 文档图标 emoji.
    pub icon: Option<String>,
    /// Plain text body, used for search and the list snippet.
    pub body: std::sync::Arc<str>,
    /// Its 日期提醒, for the system notifications.
    pub reminders: Vec<crate::model::InlineReminder>,
    /// Its @文档 mentions, for the 反向引用 of the documents they point at.
    pub links: Vec<crate::model::DocLink>,
}

pub struct Store {
    file_changes: Vec<std::sync::Weak<std::sync::Mutex<Vec<FileDelta>>>>,
    loaded: std::cell::RefCell<HashMap<String, String>>,
    /// What `list` parsed from each file, kept while its mtime and size stay
    /// the same: re-reading every document on each window activation stalled
    /// the main thread for seconds on big or iCloud-evicted libraries.
    parsed: HashMap<String, (std::time::SystemTime, u64, Parsed)>,
    root: PathBuf,
    index: HashMap<String, Meta>,
    trash: HashMap<String, Trashed>,
    /// Problems found while opening the library (a damaged index recovered
    /// from its backup …), for the window to tell the user once.
    pub warnings: Vec<String>,
}

/// The parts of an `Entry` that come from the document file.
#[derive(Clone)]
struct Parsed { title: String, icon: Option<String>, body: std::sync::Arc<str>, reminders: Vec<crate::model::InlineReminder>, links: Vec<crate::model::DocLink> }

/// One write to the indexes: several copies of the app may share a library
/// (builds tested side by side), so this is a short mutex, not a
/// single-instance guard. Released when the write is done.
struct WriteLock(std::fs::File);

impl Drop for WriteLock {
    fn drop(&mut self) { let _ = self.0.unlock(); }
}

/// Version of the on-disk layout, kept in `format.json`. Bump it when a
/// change would make older builds misread the library.
pub const FORMAT: u32 = 6;

#[path = "folders.rs"]
mod folders;

#[derive(Serialize, Deserialize)]
struct FormatMarker {
    format: u32,
}

pub fn same_path(left: &Path, right: &Path) -> bool {
    let left=std::fs::canonicalize(left).unwrap_or_else(|_|normalized_path(left));
    let right=std::fs::canonicalize(right).unwrap_or_else(|_|normalized_path(right));
    #[cfg(windows)]
    {left.to_string_lossy().to_lowercase()==right.to_string_lossy().to_lowercase()}
    #[cfg(not(windows))]
    {left==right}
}

fn normalized_path(path: &Path) -> PathBuf {
    let path=if path.is_absolute(){path.to_path_buf()}else{std::env::current_dir().unwrap_or_default().join(path)};
    let mut normalized=PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir=>{},
            Component::ParentDir=>{normalized.pop();},
            _=>normalized.push(component.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
fn atomic_write_test_pause(stage: &str) {
    if std::env::var("PUREOFFICE_TEST_ATOMIC_STAGE").ok().as_deref()!=Some(stage) { return; }
    let serial=std::env::var_os("PUREOFFICE_TEST_ATOMIC_SERIAL").is_some();
    if let Some(ready)=std::env::var_os("PUREOFFICE_TEST_ATOMIC_READY") { std::fs::write(ready,stage).unwrap(); }
    else if !serial { return; }
    if serial {
        println!("PUREOFFICE_QEMU_STAGE:{stage}");
        std::io::Write::flush(&mut std::io::stdout()).unwrap();
    }
    loop { std::thread::sleep(std::time::Duration::from_secs(1)); }
}

/// Write `bytes` to `path` through a temporary file, so a crash leaves
/// either the old or the new contents.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let tmp = PathBuf::from(tmp);
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        #[cfg(test)]
        atomic_write_test_pause("temp-created");
        file.write_all(bytes)?;
        #[cfg(test)]
        atomic_write_test_pause("written");
        file.sync_all()?;
        #[cfg(test)]
        atomic_write_test_pause("file-synced");
        std::fs::rename(&tmp, path)?;
        #[cfg(test)]
        atomic_write_test_pause("renamed");
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            std::fs::File::open(parent)?.sync_all()?;
            #[cfg(test)]
            atomic_write_test_pause("directory-synced");
        }
        Ok(())
    })();
    if result.is_err() { let _ = std::fs::remove_file(&tmp); }
    result
}

fn with_suffix(path: &std::path::Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(suffix);
    PathBuf::from(p)
}

/// Read a JSON index written by `save_json`. A file that exists but does not
/// parse is set aside as `<name>.corrupt-<time>` (never overwritten) and the
/// previous version, `<name>.bak`, is used instead.
fn load_json<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, what: &str, warnings: &mut Vec<String>) -> T {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            warnings.push(format!("无法读取{what}：{e}"));
            return T::default();
        }
    };
    if let Ok(v) = serde_json::from_slice(&bytes) {
        return v;
    }
    let aside = with_suffix(path, &format!(".corrupt-{}", now()));
    let _ = std::fs::rename(path, &aside);
    let name = aside.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match std::fs::read(with_suffix(path, ".bak")).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(v) => {
            warnings.push(format!("{what}已损坏，已从备份恢复（原文件保留为 {name}）"));
            v
        }
        None => {
            warnings.push(format!("{what}已损坏且没有可用备份，部分文档的置顶、层级等信息已重置（原文件保留为 {name}）"));
            T::default()
        }
    }
}

/// A JSON file as another copy of the app left it, if it can be read right now.
fn reread<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Atomically replace a JSON index, keeping the version it replaces as
/// `<name>.bak` for `load_json`.
fn save_json<T: Serialize>(path: &std::path::Path, v: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(v)?;
    if path.exists() {
        write_atomic(&with_suffix(path, ".bak"), &std::fs::read(path)?)?;
    }
    write_atomic(path, &bytes)
}

/// Image path for an image block source (only local files are displayed).
pub fn image_path(src: &str) -> Option<PathBuf> {
    let p = PathBuf::from(src.strip_prefix("file://").unwrap_or(src));
    if p.is_absolute() {
        return Some(p);
    }
    // Relative to the library (`assets/…`); not a URI or a cloud token.
    (!src.is_empty() && !src.contains(':') && src.contains('/')).then(|| Store::root_dir().join(p))
}

/// Export only files belonging to this library, including after symlink resolution.
pub fn export_path(src: &str) -> Option<PathBuf> {
    export_path_in(&Store::root_dir(), src)
}

pub fn export_path_in(root: &std::path::Path, src: &str) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let raw = std::path::Path::new(src.strip_prefix("file://").unwrap_or(src));
    let path = if raw.is_absolute() { raw.to_path_buf() } else { root.join(raw) }.canonicalize().ok()?;
    (path.starts_with(root) && path.is_file()).then_some(path)
}

/// A picture of a document: extracted under `root` (the app's data folder), or in the library,
/// where pictures were put before and a note's are.
pub fn own_file(root: &std::path::Path, src: &str) -> Option<PathBuf> { first_in([root, &Store::root_dir()], src) }

fn first_in(roots: [&std::path::Path; 2], src: &str) -> Option<PathBuf> { roots.into_iter().find_map(|root| export_path_in(root, src)) }

pub const EXPORT_FILE_LIMIT: u64 = 256 * 1024 * 1024;

/// Bound the actual read as well as metadata: files can grow after inspection.
pub fn read_bounded(path: &std::path::Path, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    anyhow::ensure!(file.metadata()?.len() <= limit, "文件超过导出大小限制");
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= limit, "文件超过导出大小限制");
    Ok(bytes)
}

impl Store {
    /// `PURE_OFFICE_HOME`, else a folder of
    /// its own in the user's Documents, where they can see and back it up.
    pub fn root_dir() -> PathBuf {
        if let Some(home)=std::env::var_os("PURE_OFFICE_HOME") { return PathBuf::from(home); }
        #[cfg(test)]
        {
            static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
            ROOT.get_or_init(|| {
                let stamp=std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
                std::env::temp_dir().join(format!("pureoffice-core-test-{}-{stamp}",std::process::id()))
            }).clone()
        }
        #[cfg(not(test))]
        { dirs::document_dir().or_else(|| dirs::home_dir().map(|h| h.join("Documents"))).unwrap_or_else(|| PathBuf::from(".")).join("PureOffice") }
    }

    /// Where pasted / inserted images are copied to.
    pub fn assets_dir() -> PathBuf {
        let d = Self::root_dir().join("assets");
        let _ = std::fs::create_dir_all(&d);
        d
    }

    pub fn open() -> Result<Self> {
        Self::open_at(Self::root_dir())
    }

    pub fn open_at(root: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(root.join("docs"))?;
        let mut warnings = vec![];
        let marker = root.join("format.json");
        match std::fs::read(&marker).ok().and_then(|b| serde_json::from_slice::<FormatMarker>(&b).ok()) {
            Some(m) if m.format > FORMAT => anyhow::bail!("这个文档库由更新版本的 PureOffice 创建，请升级后再打开"),
            Some(_) => {}
            None => write_atomic(&marker, &serde_json::to_vec_pretty(&FormatMarker { format: FORMAT })?)?,
        }
        let index = load_json(&root.join("index.json"), "文档索引", &mut warnings);
        let trash = load_json(&root.join("trash").join("index.json"), "回收站索引", &mut warnings);
        let mut store = Store { file_changes: vec![], root, index, trash, warnings, loaded: Default::default(), parsed: HashMap::new() };
        store.migrate_folders()?;
        if let Ok(entries) = std::fs::read_dir(store.recovery_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|x| x != "xml") { continue; }
                let restored = (|| -> Result<()> {
                    let mut doc = docxml::parse(&std::fs::read_to_string(&path)?)?;
                    doc.title = crate::model::RichText::plain(format!("{} (recovered copy)", doc.title.text));
                    store.create_from(&doc)?;
                    std::fs::remove_file(&path)?;
                    Ok(())
                })();
                store.warnings.push(match restored {
                    Ok(()) => "已恢复上次退出时未保存的文档副本".into(),
                    Err(e) => format!("恢复副本仍保留在 {}：{e}", path.display()),
                });
            }
        }
        Ok(store)
    }

    fn recovery_dir(&self) -> PathBuf {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.root.hash(&mut hash);
        dirs::data_local_dir().unwrap_or_else(std::env::temp_dir)
            .join("pureoffice/recovery").join(format!("{:016x}", hash.finish()))
    }

    pub fn recover_later(&self, doc: &Document) -> Result<()> {
        let dir = self.recovery_dir();
        std::fs::create_dir_all(&dir)?;
        write_atomic(&dir.join(format!("{}.xml", uuid::Uuid::new_v4())), docxml::serialize(doc).as_bytes())
    }

    fn path(&self, id: &str) -> PathBuf {
        self.root.join("docs").join(format!("{id}.xml"))
    }

    /// Take the library's write lock and adopt what other copies wrote since
    /// this one last looked. Every change is written through, so memory holds
    /// nothing the disk does not. A lock failure must never allow an unguarded write.
    fn begin_write(&mut self) -> Result<WriteLock> {
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.root.join(".lock"))?;
        f.lock()?;
        let lock = WriteLock(f);
        let marker: FormatMarker = serde_json::from_slice(&std::fs::read(self.root.join("format.json"))?)?;
        anyhow::ensure!(marker.format <= FORMAT, "这个文档库由更新版本的 PureOffice 创建，请升级后再打开");
        // An unreadable index is not judged here (that is `open`'s job): the
        // version in memory is written back unchanged.
        if let Some(index) = reread(&self.root.join("index.json")) { self.index = index; }
        if let Some(trash) = reread(&self.root.join("trash").join("index.json")) { self.trash = trash; }
        Ok(lock)
    }

    fn save_index(&self) -> Result<()> {
        save_json(&self.root.join("index.json"), &self.index)
    }

    /// All documents found on disk. A `.xml` file dropped into `docs/` by hand
    /// is picked up too.
    pub fn list(&mut self) -> Vec<Entry> {
        let _lock = match self.begin_write() {
            Ok(lock) => Some(lock),
            Err(e) => { self.warnings.push(format!("无法锁定文档库：{e}")); None }
        };
        let mut out = vec![];
        let Ok(rd) = std::fs::read_dir(self.root.join("docs")) else { return out };
        let mut dirty = false;
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("xml") {
                continue;
            }
            let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
            let md = e.metadata().ok();
            let stamp = md.as_ref().and_then(|m| Some((m.modified().ok()?, m.len())));
            let parsed = match self.parsed.get(&id).filter(|c| stamp == Some((c.0, c.1))) {
                Some(c) => c.2.clone(),
                None => {
                    let Ok(xml) = std::fs::read_to_string(&p) else { continue };
                    let doc = docxml::parse(&xml).unwrap_or_default();
                    let parsed = Parsed { title: doc.title.text.clone(), icon: doc.icon.clone(), body: doc.plain_text().into(), reminders: doc.reminders(), links: doc.doc_links() };
                    if let Some((t, len)) = stamp { self.parsed.insert(id.clone(), (t, len, parsed.clone())); }
                    parsed
                }
            };
            let meta = self.index.entry(id.clone()).or_insert_with(|| {
                dirty = true;
                let m = md
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or_else(now);
                Meta { created: m, modified: m, ..Default::default() }
            });
            let Parsed { title, icon, body, reminders, links } = parsed;
            out.push(Entry { id, meta: meta.clone(), title, icon, body, reminders, links });
        }
        // Folders in id order: the index is a HashMap, whose order changes every time it is re-read.
        let mut folders: Vec<(&String, &Meta)> = self.index.iter().filter(|(_, m)| m.folder.is_some()).collect();
        folders.sort_by(|a, b| a.0.cmp(b.0));
        for (id, meta) in folders {
            let title = meta.folder.clone().unwrap_or_default();
            out.push(Entry { id: id.clone(), meta: meta.clone(), title, icon: None, body: Default::default(), reminders: vec![], links: vec![] });
        }
        let seen: std::collections::HashSet<&str> = out.iter().map(|e| e.id.as_str()).collect();
        self.parsed.retain(|id, _| seen.contains(id.as_str()));
        if dirty && _lock.is_some() {
            let _ = self.save_index();
        }
        out
    }

    pub fn load(&self, id: &str) -> Result<Document> {
        docxml::parse(&std::fs::read_to_string(self.path(id))?)
    }

    /// Only opening an editor establishes a new save baseline; previews must
    /// not hide external changes from an already open editor.
    pub fn load_for_edit(&self, id: &str, shared: bool) -> Result<Document> {
        let xml = std::fs::read_to_string(self.path(id))?;
        let doc = docxml::parse(&xml)?;
        if !shared { self.loaded.borrow_mut().insert(id.to_string(), xml); }
        Ok(doc)
    }

    /// Release a closed editor's conflict-detection baseline, after its last window saved.
    pub fn forget_loaded(&self, id: &str) { self.loaded.borrow_mut().remove(id); }

    pub fn save(&mut self, id: &str, doc: &Document) -> Result<Meta> {
        let _lock = self.begin_write()?;
        self.save_now(id, doc)
    }

    /// `save` for callers that already hold the write lock.
    fn save_now(&mut self, id: &str, doc: &Document) -> Result<Meta> {
        crate::move_revision::validate(doc).map_err(anyhow::Error::msg)?;
        crate::column_revision::validate(doc).map_err(anyhow::Error::msg)?;
        let xml = docxml::serialize(doc);
        if let Some(previous) = self.loaded.borrow().get(id) {
            let disk = std::fs::read_to_string(self.path(id))?;
            anyhow::ensure!(&disk == previous || disk == xml, "文档已被另一个实例修改，未覆盖磁盘内容。请另存副本或重新载入磁盘版本");
        }
        write_atomic(&self.path(id), xml.as_bytes())?;
        self.loaded.borrow_mut().insert(id.to_string(), xml);
        let t = now();
        let m = self.index.entry(id.to_string()).or_insert(Meta { created: t, modified: t, ..Default::default() });
        m.modified = t;
        let m = m.clone();
        self.save_index()?;
        Ok(m)
    }

    pub fn create(&mut self) -> Result<(String, Document)> {
        let doc = Document::default();
        let id = self.create_from(&doc)?;
        Ok((id, doc))
    }

    /// Save `doc` as a new document (创建副本, import).
    pub fn create_from(&mut self, doc: &Document) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let _lock = self.begin_write()?;
        self.save_now(&id, doc)?;
        self.record_file_change(&id, None);
        Ok(id)
    }

    /// Size of the document on disk, plus the local images and files it references.
    pub fn size_of(&self, id: &str, doc: &Document) -> u64 {
        let mut n = std::fs::metadata(self.path(id)).map(|m| m.len()).unwrap_or(0);
        for src in doc.asset_sources() {
            if let Some(p) = image_path(&src) {
                n += std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            }
        }
        n
    }

    /// Move a document to the 回收站; `root` is the page whose deletion
    /// takes it along (`None`: deleted itself).
    pub fn delete(&mut self, id: &str, root: Option<&str>) -> Result<()> {
        let _lock = self.begin_write()?;
        let before = self.file_state(id);
        let target = self.trash_path(id);
        anyhow::ensure!(!target.try_exists()?, "回收站已存在同名文档，未覆盖：{id}");
        std::fs::create_dir_all(self.root.join("trash"))?;
        // Persist destination metadata before moving content. An interrupted
        // move leaves an extra index entry, never an unindexed trashed file.
        let mut trash = self.trash.clone();
        let meta = self.index.get(id).cloned().unwrap_or_default();
        trash.insert(id.to_string(), Trashed { meta, deleted: now(), root: root.map(str::to_string) });
        save_json(&self.root.join("trash/index.json"), &trash)?;
        self.trash = trash;
        if self.index.get(id).is_none_or(|m| m.folder.is_none()) { std::fs::rename(self.path(id), target)?; }
        self.index.remove(id);
        // Content has moved: cleanup failure must not report deletion as failed.
        if let Err(e) = self.save_index() {
            self.warnings.push(format!("文档已移入回收站，文档索引清理失败：{e}"));
        }
        self.record_file_change(id, before);
        Ok(())
    }

    pub fn trash_dir(&self) -> PathBuf {
        let d = self.root.join("trash");
        let _ = std::fs::create_dir_all(&d);
        d
    }

    fn trash_path(&self, id: &str) -> PathBuf {
        self.root.join("trash").join(format!("{id}.xml"))
    }

    fn save_trash(&self) -> Result<()> {
        save_json(&self.trash_dir().join("index.json"), &self.trash)
    }

    /// `id` and the pages deleted along with it.
    fn trash_group(&self, id: &str) -> Vec<String> {
        let mut out = vec![id.to_string()];
        out.extend(self.trash.iter().filter(|(k, t)| t.root.as_deref() == Some(id) && k.as_str() != id).map(|(k, _)| k.clone()));
        out
    }

    /// The 回收站, newest first: one row per deleted page (its child pages
    /// ride along). Files trashed by older versions are adopted, and pages
    /// past 30 days are removed for good.
    pub fn list_trash(&mut self) -> Vec<TrashEntry> {
        let _lock = match self.begin_write() {
            Ok(lock) => Some(lock),
            Err(e) => { self.warnings.push(format!("无法锁定文档库：{e}")); None }
        };
        let dir = self.trash_dir();
        let mut dirty = false;
        let mut on_disk = std::collections::HashSet::new();
        // Unreadable folder: list what the index knows, and leave it alone.
        let listed = std::fs::read_dir(&dir);
        let mut readable = listed.is_ok();
        if let Ok(rd) = listed {
            for entry in rd {
                let e = match entry {
                    Ok(e) => e,
                    Err(e) => {
                        readable = false;
                        self.warnings.push(format!("回收站目录读取不完整：{e}"));
                        continue;
                    }
                };
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) != Some("xml") {
                    continue;
                }
                let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
                if !self.trash.contains_key(&id) {
                    let t = e
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or_else(now);
                    // Modification time is not deletion time. Recovered orphans
                    // get a full retention period instead of immediate expiry.
                    let meta = self.index.get(&id).cloned().unwrap_or(Meta { created: t, modified: t, ..Default::default() });
                    self.trash.insert(id.clone(), Trashed { meta, deleted: now(), root: None });
                    dirty = true;
                }
                on_disk.insert(id);
            }
        }
        if readable {
            let before = self.trash.len();
            self.trash.retain(|id, t| t.meta.folder.is_some() || on_disk.contains(id));
            dirty |= self.trash.len() != before;
        }
        let cutoff = now().saturating_sub(TRASH_DAYS * 86_400);
        let expired: Vec<String> = self.trash.iter().filter(|(_, t)| t.deleted <= cutoff).map(|(k, _)| k.clone()).collect();
        for id in expired.into_iter().filter(|_| _lock.is_some()) {
            match std::fs::remove_file(self.trash_path(&id)) {
                Ok(()) => { self.trash.remove(&id); dirty = true; }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => { self.trash.remove(&id); dirty = true; }
                Err(e) => self.warnings.push(format!("无法清理过期回收站文档 {id}：{e}")),
            }
        }
        if dirty && _lock.is_some() && let Err(e) = self.save_trash() {
            self.warnings.push(format!("回收站索引保存失败：{e}"));
        }
        let mut out: Vec<TrashEntry> = self
            .trash
            .iter()
            .filter(|(_, t)| t.root.as_ref().is_none_or(|r| !self.trash.contains_key(r)))
            .map(|(id, t)| {
                let doc = std::fs::read_to_string(self.trash_path(id)).ok().and_then(|x| docxml::parse(&x).ok()).unwrap_or_default();
                TrashEntry {
                    id: id.clone(),
                    title: t.meta.folder.clone().unwrap_or_else(|| doc.title.text.clone()),
                    icon: doc.icon.clone(),
                    deleted: t.deleted,
                    parent: t.meta.parent.clone(),
                }
            })
            .collect();
        out.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// 恢复: put a deleted page (and the pages that went with it) back. True
    /// when its parent page is gone, so it landed at the top of 我的文档库.
    pub fn restore(&mut self, id: &str) -> Result<bool> {
        let _lock = self.begin_write()?;
        let group = self.trash_group(id);
        let mut index = self.index.clone();
        let parent = self.trash.get(id).and_then(|t| t.meta.parent.clone());
        let moved = parent.is_some_and(|p| !self.index_has(&p));
        for k in &group {
            let Some(t) = self.trash.get(k) else { continue };
            anyhow::ensure!(!self.path(k).try_exists()?, "文档库已存在同名文档，未覆盖：{k}");
            let mut meta = t.meta.clone();
            if k == id && moved { meta.parent = None; }
            index.insert(k.clone(), meta);
        }
        // Stage the destination metadata before the first move. On partial
        // failure, both sides retain enough metadata to retry after reopening.
        save_json(&self.root.join("index.json"), &index)?;
        self.index = index;
        for k in &group {
            if !self.trash.contains_key(k) { continue; }
            if self.trash.get(k).is_none_or(|t| t.meta.folder.is_none()) { std::fs::rename(self.trash_path(k), self.path(k)).with_context(|| format!("恢复文档 {k} 失败，已恢复的文档保留在文档库"))?; }
            self.trash.remove(k);
            self.record_file_change(k, None);
        }
        if let Err(e) = self.save_trash() {
            self.warnings.push(format!("文档已恢复，回收站索引清理失败：{e}"));
        }
        drop(_lock);
        self.migrate_folders()?;
        Ok(moved)
    }

    fn index_has(&self, id: &str) -> bool {
        self.index.get(id).is_some_and(|m| m.folder.is_some() || self.path(id).exists())
    }

    /// 彻底删除 a page from the 回收站, with the pages that went with it.
    pub fn purge(&mut self, id: &str) -> Result<()> {
        let _lock = self.begin_write()?;
        for k in self.trash_group(id) {
            match std::fs::remove_file(self.trash_path(&k)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            self.trash.remove(&k);
        }
        self.save_trash()
    }

    /// Copy a DocxXML file into the library under a fresh id.
    pub fn import(&mut self, path: &std::path::Path) -> Result<String> {
        let xml = std::fs::read_to_string(path)?;
        self.create_from(&docxml::parse(&xml)?)
    }

    pub fn set_width(&mut self, id: &str, width: PageWidth) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            m.width = width;
        }
        self.save_index()
    }

    /// 页面设置: paper, margins, header/footer for one document.
    pub fn set_page(&mut self, id: &str, page: crate::page::PageSetup) -> Result<()> {
        page.validate_paper_size().map_err(anyhow::Error::msg)?;
        self.update_meta(id, |m| m.page = page)
    }

    pub fn update_meta(&mut self, id: &str, f: impl FnOnce(&mut Meta)) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            f(m);
        }
        self.save_index()
    }

    pub fn set_catalogue(&mut self, id: &str, pinned: bool) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            m.catalogue_closed = !pinned;
        }
        self.save_index()
    }

    pub fn settings(&self) -> Settings {
        std::fs::read(self.root.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        write_atomic(&self.root.join("settings.json"), &serde_json::to_vec_pretty(s)?)
    }

    /// 重命名 a document that isn't open: rewrite its title on disk.
    pub fn rename(&mut self, id: &str, title: &str) -> Result<Meta> {
        let _lock = self.begin_write()?;
        let before = self.file_state(id);
        if self.index.get(id).is_some_and(|m| m.folder.is_some()) {
            let previous = self.index.clone();
            let m = self.index.get_mut(id).unwrap();
            m.folder = Some(title.to_string());
            m.modified = now();
            let meta = m.clone();
            if let Err(e) = self.save_index() { self.index = previous; return Err(e); }
            self.record_file_change(id, before);
            return Ok(meta);
        }
        let mut doc = self.load(id)?;
        doc.title = crate::model::RichText::plain(title);
        let meta = self.save_now(id, &doc)?;
        self.record_file_change(id, before);
        Ok(meta)
    }

    /// Note that `id` was just opened.
    pub fn touch(&mut self, id: &str) -> Option<Meta> {
        let _lock = self.begin_write().ok()?;
        let m = self.index.get_mut(id)?;
        m.opened = now();
        let m = m.clone();
        let _ = self.save_index();
        Some(m)
    }

    /// 移动到: hang `id` under `parent` (`None` = top level of 我的文档库), as its last child.
    pub fn set_parent(&mut self, id: &str, parent: Option<&str>) -> Result<Meta> {
        self.move_in_tree(id, parent, None)?;
        Ok(self.index[id].clone())
    }

    /// 收藏 / 取消收藏; returns the new 收藏时间 (0: not starred).
    pub fn set_starred(&mut self, id: &str, on: bool) -> Result<u64> {
        let _lock = self.begin_write()?;
        let t = if on { now() } else { 0 };
        if let Some(m) = self.index.get_mut(id) {
            m.starred = t;
        }
        self.save_index()?;
        Ok(t)
    }

    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            m.pinned = pinned;
        }
        self.save_index()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library in a fresh temporary folder, removed on drop.
    struct Lib(PathBuf);

    impl Lib {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("pureoffice-test-{name}-{}", uuid::Uuid::new_v4()));
            Lib(d)
        }
        fn open(&self) -> Store {
            Store::open_at(self.0.clone()).unwrap()
        }
    }

    impl Drop for Lib {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn doc(title: &str) -> Document {
        Document { title: crate::model::RichText::plain(title), ..Default::default() }
    }

    #[test]
    fn format_five_library_is_upgraded_before_saving_column_history() {
        use crate::editor::core::Core;
        use crate::model::{Block, BlockKind, RichText, Table, TableCell, TrackSettings};
        const { assert!(FORMAT > 5, "format 5 builds must refuse libraries carrying structural revision history"); }
        let lib = Lib::new("format-five-column-history");
        std::fs::create_dir_all(&lib.0).unwrap();
        std::fs::write(lib.0.join("format.json"), b"{\"format\":5}").unwrap();
        let mut store = lib.open();
        let opened: FormatMarker = serde_json::from_slice(&std::fs::read(lib.0.join("format.json")).unwrap()).unwrap();
        assert_eq!(opened.format, FORMAT);
        let table = Block::new(BlockKind::Table(Table { col_widths: vec![100.; 2], col_aligns: vec![], header_rows: 0, header_col: false,
            row_revisions: vec![None; 2], column_revisions: vec![None; 2], column_grid: None, rows: (0..2).map(|_| (0..2).map(|_| TableCell::empty()).collect()).collect() }), RichText::default());
        let table_id = table.id;
        let mut core = Core::new(Document { blocks: vec![table], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        let id = store.create_from(&core.doc).unwrap();
        core.table_insert(table_id, true, 1);
        assert!(core.table(table_id).unwrap().has_column_revisions());
        store.save(&id, &core.doc).unwrap();
        let marker: FormatMarker = serde_json::from_slice(&std::fs::read(lib.0.join("format.json")).unwrap()).unwrap();
        assert_eq!(marker.format, FORMAT, "format 5 builds must refuse libraries carrying structural revision history");
        let loaded = store.load(&id).unwrap();
        let BlockKind::Table(table) = &loaded.blocks[0].kind else { panic!() };
        assert_eq!(table.column_revisions, core.table(table_id).unwrap().column_revisions);
        assert_eq!(table.column_grid, core.table(table_id).unwrap().column_grid);
    }

    #[test]
    fn pr25_055b81c4_0001_invalid_move_save_preserves_disk_and_index() {
        use crate::editor::core::Core;
        let lib = Lib::new("invalid-move"); let mut store = lib.open();
        let mut core = Core::new(Document { blocks: ["source", "middle", "last"].into_iter().map(crate::model::Block::text).collect(), tracking: crate::model::TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        core.move_block(core.doc.blocks[0].id, core.doc.blocks[2].id, true);
        let id = store.create_from(&core.doc).unwrap();
        let before = std::fs::read(store.path(&id)).unwrap(); let index = std::fs::read(lib.0.join("index.json")).unwrap();
        core.doc.blocks[0].text = crate::model::RichText::plain("broken");
        assert!(store.save(&id, &core.doc).is_err(), "mismatched move pair was saved");
        assert_eq!(std::fs::read(store.path(&id)).unwrap(), before);
        assert_eq!(std::fs::read(lib.0.join("index.json")).unwrap(), index);
        assert!(store.load(&id).is_ok());
        assert!(store.create_from(&core.doc).is_err());
    }

    #[test]
    fn same_path_resolves_existing_and_missing_aliases() {
        let lib=Lib::new("same-path");
        std::fs::create_dir_all(lib.0.join("nested")).unwrap();
        let source=lib.0.join("source.md");
        std::fs::write(&source,b"source").unwrap();
        assert!(same_path(&source,&lib.0.join("nested/../source.md")));
        assert!(same_path(&lib.0.join("missing.md"),&lib.0.join("nested/../missing.md")));
        assert!(!same_path(&source,&lib.0.join("other.md")));
    }

    #[test]
    fn file_history_ignores_external_creations() {
        let lib = Lib::new("file-journal");
        let mut local = lib.open();
        let mut other = lib.open();
        let journal = local.track_file_changes();
        let external = other.create_from(&doc("external")).unwrap();
        let own = local.create_folder("own", None).unwrap();
        local.list();
        let changes = journal.take();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].id, own);
        local.apply_file_history(&changes, false).unwrap();
        assert!(local.list().iter().any(|e| e.id == external));
        assert_eq!(local.load(&external).unwrap().title.text, "external");
        local.apply_file_history(&changes, true).unwrap();
        assert!(local.list().iter().any(|e| e.id == own));
    }

    #[test]
    fn tree_history_uses_fresh_disk_positions() {
        let lib = Lib::new("tree-journal");
        let mut local = lib.open();
        let a = local.create_folder("a", None).unwrap();
        let b = local.create_folder("b", None).unwrap();
        let page = local.create_from(&doc("page")).unwrap();
        let mut other = lib.open();
        other.set_parent(&page, Some(&a)).unwrap();
        let journal = local.track_file_changes();
        local.set_parent(&page, Some(&b)).unwrap();
        let changes = journal.take();
        local.apply_file_history(&changes, false).unwrap();
        assert_eq!(local.index[&page].parent.as_ref(), Some(&a));
    }

    #[test]
    fn failed_lock_never_writes() {
        let lib = Lib::new("lock-failure");
        let mut s = lib.open();
        let id = s.create_from(&doc("original")).unwrap();
        std::fs::remove_file(lib.0.join(".lock")).unwrap();
        std::fs::create_dir(lib.0.join(".lock")).unwrap();
        assert!(s.save(&id, &doc("lost")).is_err());
        assert_eq!(s.load(&id).unwrap().title.text, "original");
        assert!(s.create_from(&doc("new")).is_err());
        assert!(s.delete(&id, None).is_err());
        assert_eq!(s.list().len(), 1);
    }

    #[test]
    fn recovery_preserves_both_versions_and_is_consumed_once() {
        let lib = Lib::new("recovery");
        let mut s = lib.open();
        let id = s.create_from(&doc("disk")).unwrap();
        s.recover_later(&doc("unsaved")).unwrap();
        let recovery = s.recovery_dir();
        drop(s);
        let mut s = lib.open();
        assert_eq!(s.load(&id).unwrap().title.text, "disk");
        assert!(s.list().iter().any(|e| e.title == "unsaved (recovered copy)"));
        assert_eq!(s.list().len(), 2);
        drop(s);
        assert_eq!(lib.open().list().len(), 2);
        std::fs::remove_dir_all(recovery).unwrap();
    }

    #[test]
    fn recovery_atomic_write_process_crash_keeps_old_or_new() {
        const STAGE_ENV:&str="PUREOFFICE_TEST_ATOMIC_STAGE";
        const READY_ENV:&str="PUREOFFICE_TEST_ATOMIC_READY";
        if std::env::var_os(STAGE_ENV).is_some() {
            let dir=PathBuf::from(std::env::var_os("PUREOFFICE_TEST_ATOMIC_DIR").unwrap());
            let id=std::env::var("PUREOFFICE_TEST_ATOMIC_ID").unwrap();
            let meta=crate::recovery::BackupMeta {id,title:"new".into(),path:None,saved_at:2,kind:"md".into()};
            crate::recovery::write(&dir,&meta,b"new complete recovery").unwrap();
            panic!("atomic write test hook did not pause");
        }

        let stages=if cfg!(unix) {
            vec!["temp-created","written","file-synced","renamed","directory-synced"]
        } else {
            vec!["temp-created","written","file-synced","renamed"]
        };
        for stage in stages {
            let lib=Lib::new("atomic-process-crash");
            let id=uuid::Uuid::new_v4().to_string();
            let old=crate::recovery::BackupMeta {id:id.clone(),title:"old".into(),path:None,saved_at:1,kind:"md".into()};
            crate::recovery::write(&lib.0,&old,b"old complete recovery").unwrap();
            let ready=lib.0.join("ready");
            let mut child=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","store::tests::recovery_atomic_write_process_crash_keeps_old_or_new","--nocapture"])
                .env(STAGE_ENV,stage)
                .env(READY_ENV,&ready)
                .env("PUREOFFICE_TEST_ATOMIC_DIR",&lib.0)
                .env("PUREOFFICE_TEST_ATOMIC_ID",&id)
                .spawn().unwrap();
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(15);
            while !ready.exists() {
                if let Some(status)=child.try_wait().unwrap() { panic!("process-crash child exited before {stage}: {status}"); }
                if std::time::Instant::now()>=deadline {
                    let _=child.kill();let _=child.wait();panic!("process-crash child did not reach {stage}");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            child.kill().unwrap();
            let status=child.wait().unwrap();
            assert!(!status.success(),"process-crash child unexpectedly exited successfully at {stage}");
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                assert!(status.signal().is_some(),"child was not interrupted by a signal at {stage}");
            }
            let renamed=matches!(stage,"renamed"|"directory-synced");
            let expected=if renamed {b"new complete recovery".as_slice()} else {b"old complete recovery".as_slice()};
            assert_eq!(crate::recovery::read(&lib.0,&id).unwrap().as_slice(),expected,"stage {stage}");
            let entries=crate::recovery::list(&lib.0);
            assert_eq!(entries.len(),1,"orphan temp listed at {stage}");
            assert_eq!(entries[0].title,if renamed {"new"} else {"old"});
            let orphan_temps=std::fs::read_dir(&lib.0).unwrap().flatten().filter(|entry|entry.path().extension().and_then(|ext|ext.to_str())==Some("tmp")).count();
            assert_eq!(orphan_temps,if renamed {0} else {1},"stage {stage}");
        }
    }

    #[test]
    #[ignore = "guest-side helper for scripts/test_recovery_qemu.py"]
    fn qemu_recovery_guest_helper() {
        let action=std::env::var("PUREOFFICE_QEMU_ACTION").expect("QEMU action");
        let dir=PathBuf::from(std::env::var_os("PUREOFFICE_QEMU_RECOVERY_DIR").expect("QEMU recovery directory"));
        let target_id="qemu-target";
        let committed_id="qemu-committed";
        let meta=|id:&str,title:&str,saved_at|crate::recovery::BackupMeta {id:id.into(),title:title.into(),path:None,saved_at,kind:"md".into()};
        match action.as_str() {
            "prepare"=>{
                std::fs::create_dir_all(&dir).unwrap();
                crate::recovery::write(&dir,&meta(target_id,"old",1),b"old complete recovery").unwrap();
                crate::recovery::write(&dir,&meta(committed_id,"committed",2),b"committed baseline").unwrap();
                println!("PUREOFFICE_QEMU_BASELINE_READY");
                std::io::Write::flush(&mut std::io::stdout()).unwrap();
            }
            "write"=>{
                let stage=std::env::var("PUREOFFICE_TEST_ATOMIC_STAGE").expect("QEMU crash stage");
                crate::recovery::write(&dir,&meta(target_id,"new",3),b"new complete recovery").unwrap();
                panic!("QEMU atomic write passed requested stage {stage}");
            }
            "verify"=>{
                let stage=std::env::var("PUREOFFICE_QEMU_EXPECT_STAGE").expect("QEMU expected stage");
                let entries=crate::recovery::list(&dir);
                assert_eq!(entries.len(),2,"orphan temporary file was listed");
                let target=entries.iter().find(|entry|entry.id==target_id).expect("target recovery record");
                let committed=entries.iter().find(|entry|entry.id==committed_id).expect("committed recovery record");
                assert_eq!(committed.title,"committed");
                assert_eq!(crate::recovery::read(&dir,committed_id).unwrap(),b"committed baseline");
                let bytes=crate::recovery::read(&dir,target_id).unwrap();
                let state=if bytes==b"old complete recovery" {assert_eq!(target.title,"old");"old"}
                    else if bytes==b"new complete recovery" {assert_eq!(target.title,"new");"new"}
                    else {panic!("unexpected or partial recovery payload")};
                match stage.as_str() {
                    "baseline"=>assert_eq!(state,"old", "prepared target must be old"),
                    "temp-created"|"written"|"file-synced"=>assert_eq!(state,"old", "pre-rename target must remain old"),
                    "renamed"=>{},
                    "directory-synced"=>assert_eq!(state,"new", "directory-synced target must be new"),
                    _=>panic!("unknown QEMU crash stage {stage}"),
                }
                println!("PUREOFFICE_QEMU_VERIFY_OK:{stage}:{state}");
                std::io::Write::flush(&mut std::io::stdout()).unwrap();
            }
            "verify-corrupt"=>{
                let entries=crate::recovery::list(&dir);
                assert_eq!(entries.len(),1,"damaged recovery record was listed");
                assert!(!entries.iter().any(|entry|entry.id==target_id));
                let committed=entries.iter().find(|entry|entry.id==committed_id).expect("committed recovery record");
                assert_eq!(committed.title,"committed");
                assert_eq!(crate::recovery::read(&dir,committed_id).unwrap(),b"committed baseline");
                let target_path=dir.join(format!("{target_id}.recovery"));
                assert!(target_path.is_file(),"damaged recovery file was deleted");
                let damaged=std::fs::read(&target_path).unwrap();
                let error=crate::recovery::read(&dir,target_id).expect_err("damaged recovery record was accepted");
                assert!(error.to_string().contains("Recovery record integrity check failed"),"{error:#}");
                assert_eq!(std::fs::read(&target_path).unwrap(),damaged,"failed read changed damaged recovery bytes");
                println!("PUREOFFICE_QEMU_CORRUPT_VERIFY_OK:list-excluded:read-rejected:file-preserved");
                std::io::Write::flush(&mut std::io::stdout()).unwrap();
            }
            _=>panic!("unknown QEMU action {action}"),
        }
    }

    #[test]
    fn atomic_write_cleans_failed_temporary_files() {
        let lib = Lib::new("atomic-failure");
        std::fs::create_dir_all(lib.0.join("target")).unwrap();
        assert!(write_atomic(&lib.0.join("target"), b"new").is_err());
        assert_eq!(std::fs::read_dir(&lib.0).unwrap().count(), 1);
    }

    #[test]
    fn exports_stay_in_library_and_reads_are_bounded() {
        let lib = Lib::new("export");
        let outside = Lib::new("outside");
        std::fs::create_dir_all(lib.0.join("assets")).unwrap();
        std::fs::create_dir_all(&outside.0).unwrap();
        std::fs::write(lib.0.join("assets/good"), b"1234").unwrap();
        std::fs::write(outside.0.join("secret"), b"secret").unwrap();
        assert!(export_path_in(&lib.0, "assets/good").is_some());
        assert!(export_path_in(&lib.0, &outside.0.join("secret").to_string_lossy()).is_none());
        let traversal = format!("../{}/secret", outside.0.file_name().unwrap().to_string_lossy());
        assert!(export_path_in(&lib.0, &traversal).is_none());
        #[cfg(unix)] {
            std::os::unix::fs::symlink(&outside.0, lib.0.join("assets/link")).unwrap();
            assert!(export_path_in(&lib.0, "assets/link/secret").is_none());
        }
        // A document's pictures are in either of two folders, and nowhere else.
        let app = Lib::new("export-app");
        std::fs::create_dir_all(app.0.join("assets")).unwrap();
        std::fs::write(app.0.join("assets/new"), b"12").unwrap();
        let found = |file: PathBuf| first_in([&app.0, &lib.0], &file.to_string_lossy()).is_some();
        assert_eq!([app.0.join("assets/new"), lib.0.join("assets/good"), outside.0.join("secret")].map(found), [true, true, false]);
        assert!(read_bounded(&lib.0.join("assets/good"), 3).is_err());
        assert_eq!(read_bounded(&lib.0.join("assets/good"), 4).unwrap(), b"1234");
    }

    #[test]
    fn save_list_and_reopen() {
        let lib = Lib::new("basic");
        let mut s = lib.open();
        assert!(s.warnings.is_empty());
        let id = s.create_from(&doc("一")).unwrap();
        s.set_pinned(&id, true).unwrap();
        let mut s = lib.open();
        let list = s.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "一");
        assert!(list[0].meta.pinned);
        assert!(lib.0.join("format.json").is_file());
    }

    #[test]
    fn list_rereads_only_changed_files() {
        let lib = Lib::new("listcache");
        let mut s = lib.open();
        let a = s.create_from(&doc("一")).unwrap();
        let b = s.create_from(&doc("二")).unwrap();
        assert_eq!(s.list().len(), 2);
        // Another app edits b. a is unchanged on disk, so list keeps what it
        // parsed before (marked here to tell it from a re-read).
        std::fs::write(s.path(&b), docxml::serialize(&doc("二改"))).unwrap();
        let ap = s.path(&a);
        let stamp = std::fs::metadata(&ap).unwrap().modified().unwrap();
        s.parsed.get_mut(&a).unwrap().2.title = "缓存".into();
        assert_eq!(std::fs::metadata(&ap).unwrap().modified().unwrap(), stamp);
        let titles = |s: &mut Store| { let mut t: Vec<_> = s.list().into_iter().map(|e| e.title).collect(); t.sort(); t };
        assert_eq!(titles(&mut s), ["二改", "缓存"]);
        // Saving through the store, or deleting the file, is seen too.
        s.save(&a, &doc("一改")).unwrap();
        assert_eq!(titles(&mut s), ["一改", "二改"]);
        std::fs::remove_file(s.path(&b)).unwrap();
        assert_eq!(titles(&mut s), ["一改"]);
        assert_eq!(s.parsed.len(), 1);
    }

    #[test]
    fn custom_global_and_section_setups_survive_library_reopen() {
        let lib = Lib::new("custom-paper");
        let mut store = lib.open();
        let id = store.create_from(&doc("Custom paper")).unwrap();
        let mut global = crate::page::PageSetup::default();
        global.custom_paper_mm = Some((210.12345, 297.543_2));
        store.set_page(&id, global.clone()).unwrap();
        let mut section = crate::page::PageSetup::default();
        section.custom_paper_mm = Some((190.12, 260.34));
        section.portrait = false;
        let document = Document {
            blocks: vec![crate::model::Block::new(crate::model::BlockKind::Section { setup: Box::new(section.clone()), raw: String::new(), source_hf_refs: None }, crate::model::RichText::default())],
            ..Default::default()
        };
        store.save(&id, &document).unwrap();
        drop(store);

        let mut reopened = lib.open();
        let entry = reopened.list().into_iter().find(|entry| entry.id == id).unwrap();
        assert_eq!(entry.meta.page, global);
        let loaded = reopened.load(&id).unwrap();
        let crate::model::BlockKind::Section { setup, .. } = &loaded.blocks[0].kind else { panic!("section setup missing") };
        assert_eq!(setup.custom_paper_mm, section.custom_paper_mm);
        assert_eq!(setup.portrait, section.portrait);
        assert_eq!((setup.sect_pr().pg_w, setup.sect_pr().pg_h), (section.sect_pr().pg_w, section.sect_pr().pg_h));

        let mut invalid = global;
        invalid.custom_paper_mm = Some((f32::NAN, 200.));
        assert!(reopened.set_page(&id, invalid).is_err());
    }

    #[test]
    fn reopening_after_releasing_baseline_still_detects_conflicts() {
        let lib = Lib::new("released-baseline");
        let mut s = lib.open();
        let id = s.create_from(&doc("initial")).unwrap();
        s.load_for_edit(&id, false).unwrap();
        s.forget_loaded(&id);
        std::fs::write(s.path(&id), docxml::serialize(&doc("external before reopen"))).unwrap();
        let reopened = s.load_for_edit(&id, false).unwrap();
        assert_eq!(reopened.title.text, "external before reopen");
        s.save(&id, &reopened).unwrap();
        let external = docxml::serialize(&doc("external after reopen"));
        std::fs::write(s.path(&id), &external).unwrap();
        assert!(s.save(&id, &doc("local edit")).is_err());
        assert_eq!(std::fs::read_to_string(s.path(&id)).unwrap(), external);
    }

    #[test]
    fn corrupt_index_falls_back_to_backup() {
        let lib = Lib::new("corrupt");
        let mut s = lib.open();
        let id = s.create_from(&doc("一")).unwrap();
        s.set_pinned(&id, true).unwrap();
        // The second write left the first (pinned: false) as the backup;
        // one more makes the backup pinned too.
        s.set_starred(&id, true).unwrap();
        std::fs::write(lib.0.join("index.json"), b"{ not json").unwrap();
        let mut s = lib.open();
        assert_eq!(s.warnings.len(), 1, "{:?}", s.warnings);
        assert!(s.warnings[0].contains("已从备份恢复"));
        assert!(s.list()[0].meta.pinned);
        // The damaged file is kept for inspection, not overwritten.
        let kept = std::fs::read_dir(&lib.0).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("index.json.corrupt-")).count();
        assert_eq!(kept, 1);
    }

    #[test]
    fn corrupt_index_without_backup_still_lists_documents() {
        let lib = Lib::new("nobak");
        let mut s = lib.open();
        s.create_from(&doc("一")).unwrap();
        std::fs::write(lib.0.join("index.json"), b"garbage").unwrap();
        let _ = std::fs::remove_file(lib.0.join("index.json.bak"));
        let mut s = lib.open();
        assert!(s.warnings[0].contains("没有可用备份"));
        assert_eq!(s.list().len(), 1);
    }

    #[test]
    fn pages_with_children_become_folders_in_their_old_order() {
        // A FORMAT 1 library: 父 holds 子一 (older) and 子二 (newer).
        let lib = Lib::new("migrate");
        let mut s = lib.open();
        let p = s.create_from(&doc("父")).unwrap();
        let a = s.create_from(&doc("子一")).unwrap();
        let b = s.create_from(&doc("子二")).unwrap();
        drop(s);
        let path = lib.0.join("index.json");
        let mut index: HashMap<String, Meta> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for (k, created) in [(&a, 100), (&b, 200)] {
            let m = index.get_mut(k).unwrap();
            m.parent = Some(p.clone());
            m.created = created;
            m.order = 0;
        }
        std::fs::write(&path, serde_json::to_vec(&index).unwrap()).unwrap();
        std::fs::write(lib.0.join("format.json"), b"{\"format\": 1}").unwrap();

        let mut s = lib.open();
        let list = s.list();
        let folder = list.iter().find(|e| e.meta.folder.as_deref() == Some("父")).expect("父 became a folder");
        assert!(folder.meta.parent.is_none());
        let mut inside: Vec<&Entry> = list.iter().filter(|e| e.meta.parent.as_deref() == Some(folder.id.as_str())).collect();
        inside.sort_by_key(|e| (e.meta.place(), e.id.clone()));
        let titles: Vec<&str> = inside.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["父", "子一", "子二"], "the page first, then its children oldest first");
        assert!(lib.0.join("index.before-folders.json").exists());
        assert!(String::from_utf8(std::fs::read(lib.0.join("format.json")).unwrap()).unwrap().contains(&FORMAT.to_string()));
    }

    #[test]
    fn custom_paper_data_upgrades_format_two_library_before_old_builds_can_resave_it() {
        let lib = Lib::new("custom-paper-format");
        let mut store = lib.open();
        let mut global = crate::page::PageSetup::default();
        global.custom_paper_mm = Some((600., 900.));
        let mut section_setup = crate::page::PageSetup::default();
        section_setup.custom_paper_mm = Some((420., 594.));
        let section = crate::model::Block::new(crate::model::BlockKind::Section {
            setup: Box::new(section_setup.clone()), raw: String::new(), source_hf_refs: None,
        }, crate::model::RichText::default());
        let id = store.create_from(&Document { blocks: vec![section], ..Default::default() }).unwrap();
        store.set_page(&id, global.clone()).unwrap();
        drop(store);

        std::fs::write(lib.0.join("format.json"), b"{\"format\": 2}").unwrap();
        let mut store = Store::open_at(lib.0.clone()).unwrap();
        assert_eq!(store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page.custom_paper_mm, global.custom_paper_mm);
        let document = store.load(&id).unwrap();
        let crate::model::BlockKind::Section { setup, .. } = &document.blocks[0].kind else { panic!("section missing") };
        assert_eq!(setup.custom_paper_mm, section_setup.custom_paper_mm);
        let marker: FormatMarker = serde_json::from_slice(&std::fs::read(lib.0.join("format.json")).unwrap()).unwrap();
        assert_eq!(marker.format, FORMAT);
        const { assert!(FORMAT > 2, "format 2 builds must refuse this marker instead of rewriting custom paper data"); }
    }

    #[test]
    fn newer_format_is_refused() {
        // A newer build may have changed what the index means (folders, FORMAT 2):
        // opening it here could misread and then rewrite it, so it is refused.
        let lib = Lib::new("format");
        drop(lib.open());
        std::fs::write(lib.0.join("format.json"), format!("{{\"format\": {}}}", FORMAT + 1)).unwrap();
        let err = Store::open_at(lib.0.clone()).err().expect("a newer library must not open");
        assert!(err.to_string().contains("更新版本"));
    }

    #[test]
    fn section_source_refs_survive_reopen_and_upgrade_format_three() {
        let lib = Lib::new("section-source-refs");
        let mut store = lib.open();
        let refs = [Some("headerA".into()), Some("footerA".into()), None, None, Some("firstA".into()), None];
        let section = crate::model::Block::new(crate::model::BlockKind::Section {
            setup: Box::new(crate::page::PageSetup::default()), raw: String::new(), source_hf_refs: Some(Box::new(refs.clone())),
        }, crate::model::RichText::default());
        let id = store.create_from(&Document { blocks: vec![section], ..Default::default() }).unwrap();
        drop(store);
        std::fs::write(lib.0.join("format.json"), b"{\"format\": 3}").unwrap();
        let store = Store::open_at(lib.0.clone()).unwrap();
        let document = store.load(&id).unwrap();
        let crate::model::BlockKind::Section { source_hf_refs, .. } = &document.blocks[0].kind else { panic!("section missing") };
        assert_eq!(source_hf_refs.as_deref(), Some(&refs));
        let marker: FormatMarker = serde_json::from_slice(&std::fs::read(lib.0.join("format.json")).unwrap()).unwrap();
        assert_eq!(marker.format, FORMAT);
        const { assert!(FORMAT > 3, "format 3 builds must refuse libraries carrying section source references"); }
    }

    #[test]
    fn header_footer_first_stories_survive_reopen_and_upgrade_format_four() {
        let lib = Lib::new("header-footer-first-format");
        let mut store = lib.open();
        let image = crate::page::HeaderFooterImage { offset: 4, src: "data:image/png;base64,AAAA".into(), width: Some(12.), height: Some(8.), crop: Some([0., 0., 0.5, 1.]) };
        let first = crate::page::HeaderFooter { text: "Page".into(), images: vec![image], ..Default::default() };
        let mut global = crate::page::PageSetup::default();
        global.header_first = Some(first.clone());
        let mut section_setup = crate::page::PageSetup::default();
        section_setup.footer_first = Some(crate::page::HeaderFooter::default());
        let section = crate::model::Block::new(crate::model::BlockKind::Section {
            setup: Box::new(section_setup), raw: String::new(), source_hf_refs: None,
        }, crate::model::RichText::default());
        let id = store.create_from(&Document { blocks: vec![section], ..Default::default() }).unwrap();
        store.set_page(&id, global).unwrap();
        drop(store);

        std::fs::write(lib.0.join("format.json"), b"{\"format\": 4}").unwrap();
        let mut store = Store::open_at(lib.0.clone()).unwrap();
        let page = &store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page;
        assert_eq!(page.header_first, Some(first.clone()));
        let document = store.load(&id).unwrap();
        let crate::model::BlockKind::Section { setup, .. } = &document.blocks[0].kind else { panic!("section missing") };
        assert_eq!(setup.footer_first, Some(crate::page::HeaderFooter::default()));
        let marker: FormatMarker = serde_json::from_slice(&std::fs::read(lib.0.join("format.json")).unwrap()).unwrap();
        assert_eq!(marker.format, FORMAT);
        const { assert!(FORMAT > 4, "format 4 builds must refuse libraries carrying first-story data"); }
    }

    #[test]
    fn trash_round_trip() {
        let lib = Lib::new("trash");
        let mut s = lib.open();
        // Only folders hold pages: a folder goes to the trash with what is in it.
        let a = s.create_folder("父", None).unwrap();
        let b = s.create_from(&doc("子")).unwrap();
        s.set_parent(&b, Some(&a)).unwrap();
        s.delete(&b, Some(&a)).unwrap();
        s.delete(&a, None).unwrap();
        assert!(s.list().is_empty());
        let t = s.list_trash();
        assert_eq!(t.len(), 1, "the page rides along with its folder");
        assert_eq!(t[0].title, "父");
        let mut s = lib.open();
        assert!(!s.restore(&a).unwrap());
        let list = s.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list.iter().find(|e| e.id == b).unwrap().meta.parent.as_deref(), Some(a.as_str()));
        assert!(s.list_trash().is_empty());
    }

    #[test]
    fn unreadable_trash_folder_keeps_its_index() {
        let lib = Lib::new("trashdir");
        let mut s = lib.open();
        let a = s.create_from(&doc("一")).unwrap();
        s.delete(&a, None).unwrap();
        // Swap the folder for a file: read_dir fails.
        let trash = lib.0.join("trash");
        let index = std::fs::read(trash.join("index.json")).unwrap();
        std::fs::rename(&trash, lib.0.join("trash-away")).unwrap();
        std::fs::write(&trash, b"").unwrap();
        let mut s = Store { file_changes: vec![], root: lib.0.clone(), index: HashMap::new(), trash: serde_json::from_slice(&index).unwrap(), warnings: vec![], loaded: Default::default(), parsed: HashMap::new() };
        assert_eq!(s.list_trash().len(), 1);
        assert_eq!(s.trash.len(), 1);
    }

    /// Two copies of the app on one library: neither writes back a stale
    /// index over what the other just changed.
    #[test]
    fn two_instances_keep_each_others_entries() {
        let lib = Lib::new("two");
        let mut a = lib.open();
        let mut b = lib.open();
        let one = a.create_from(&doc("一")).unwrap();
        let two = b.create_from(&doc("二")).unwrap();
        a.set_pinned(&one, true).unwrap();
        b.set_starred(&two, true).unwrap();
        let mut c = lib.open();
        let list = c.list();
        assert_eq!(list.len(), 2);
        assert!(list.iter().find(|e| e.id == one).unwrap().meta.pinned, "b kept a's entry");
        assert!(list.iter().find(|e| e.id == two).unwrap().meta.starred > 0, "a kept b's entry");
    }

    #[test]
    fn an_instance_does_not_undo_another_ones_delete() {
        let lib = Lib::new("two-del");
        let mut a = lib.open();
        let mut b = lib.open();
        let id = a.create_from(&doc("一")).unwrap();
        let two = a.create_from(&doc("二")).unwrap();
        a.delete(&id, None).unwrap();
        // `b` still has `id` in memory and changes it: it must not come back.
        b.set_pinned(&id, true).unwrap();
        let mut c = lib.open();
        assert_eq!(c.list().iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec![two.as_str()]);
        assert_eq!(c.list_trash().len(), 1);
    }

    #[test]
    fn stale_temporary_path_does_not_block_save() {
        let lib = Lib::new("savefail");
        let mut s = lib.open();
        let id = s.create_from(&doc("旧")).unwrap();
        std::fs::create_dir(lib.0.join("docs").join(format!("{id}.xml.tmp"))).unwrap();
        s.save(&id, &doc("新")).unwrap();
        assert_eq!(s.load(&id).unwrap().title.text, "新");
    }
}
