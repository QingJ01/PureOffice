//! Password-protected OOXML opens and saves.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};

const MAX_ENCRYPTED_CONTAINER_BYTES: u64 = 576 * 1024 * 1024;
const CFB_SIGNATURE: &[u8; 8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    canonical_path: PathBuf,
    handle: Arc<same_file::Handle>,
}

impl FileIdentity {
    pub fn from_file(path: &Path, file: &File) -> io::Result<Self> {
        let canonical_path = path.canonicalize()?;
        let handle = same_file::Handle::from_file(file.try_clone()?)?;
        Ok(Self { canonical_path, handle: Arc::new(handle) })
    }

    pub fn matches_path(&self, path: &Path) -> io::Result<bool> {
        match File::open(path) {
            Ok(file) => {
                let handle=same_file::Handle::from_file(file)?;
                if *self.handle==handle { return Ok(true); }
                Ok(path.canonicalize()? == self.canonical_path)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
                let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "save path has no file name"))?;
                Ok(parent.canonicalize()?.join(name) == self.canonical_path)
            }
            Err(e) => Err(e),
        }
    }
}

#[derive(Clone, Debug)]
pub struct OpenedBytes {
    pub bytes: Arc<Vec<u8>>,
    pub protected_origin: Option<FileIdentity>,
    pub kind: Option<pureoffice_opc::FileKind>,
}

#[derive(Debug)]
pub struct EncryptedSource {
    pub bytes: Arc<Vec<u8>>,
    pub identity: FileIdentity,
}

#[derive(Clone, Default)]
pub struct ProtectionState {
    password: Option<String>,
    protected_files: Vec<FileIdentity>,
    sensitive: bool,
    ambiguous_save: bool,
}

impl std::fmt::Debug for ProtectionState {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        f.debug_struct("ProtectionState")
            .field("password",&self.password.as_ref().map(|_|"[REDACTED]"))
            .field("protected_files",&self.protected_files)
            .field("sensitive",&self.sensitive)
            .field("ambiguous_save",&self.ambiguous_save)
            .finish()
    }
}

impl ProtectionState {
    pub fn opened(origin: Option<FileIdentity>) -> Self {
        let protected_files = origin.into_iter().collect::<Vec<_>>();
        Self { sensitive: !protected_files.is_empty(), protected_files, ..Self::default() }
    }

    pub fn password(&self) -> Option<&str> { self.password.as_deref() }
    pub fn encrypted(&self) -> bool { self.password.as_deref().is_some_and(|p| !p.is_empty()) }
    pub fn sensitive(&self) -> bool { self.sensitive || self.encrypted() }
    pub fn output_password(&self, kind: pureoffice_opc::FileKind) -> Option<&str> {
        let supported=matches!(kind,
            pureoffice_opc::FileKind::Docx|pureoffice_opc::FileKind::Docm|pureoffice_opc::FileKind::Dotx|pureoffice_opc::FileKind::Dotm|
            pureoffice_opc::FileKind::Xlsx|pureoffice_opc::FileKind::Xlsm|pureoffice_opc::FileKind::Xltx|
            pureoffice_opc::FileKind::Pptx|pureoffice_opc::FileKind::Pptm|pureoffice_opc::FileKind::Potx|pureoffice_opc::FileKind::Ppsx);
        self.password().filter(|p|supported&&!p.is_empty())
    }
    pub fn is_protected_path(&self, path: &Path) -> bool {
        self.protected_files.iter().any(|id|id.matches_path(path).unwrap_or(true))
    }

    pub fn set_password(&mut self, password: Option<String>) {
        if password.as_deref().is_some_and(|p| !p.is_empty()) { self.sensitive = true; }
        self.password = password;
    }

    pub fn authorize_save(&self, path: &Path, kind: pureoffice_opc::FileKind) -> Result<(), String> {
        let output_encrypted=self.output_password(kind).is_some();
        if self.ambiguous_save && !output_encrypted {
            return Err(crate::settings::tr("无法确认受保护源文件身份；请另存为加密副本。", "Protected source identity is uncertain; save an encrypted copy instead.").into());
        }
        for identity in &self.protected_files {
            match identity.matches_path(path) {
                Ok(true) if !output_encrypted => return Err(crate::settings::tr("此文件来源于受密码保护的文档，不能以未加密内容覆盖；请设置密码或另存为新文件。", "This document came from a password-protected source and cannot be overwritten unencrypted; set a password or save to a new file.").into()),
                Ok(_) => {}
                Err(e) => return Err(crate::localized_format!("无法确认保存路径是否为受保护文件：{}", "Cannot verify whether the save path aliases a protected file: {}", e)),
            }
        }
        Ok(())
    }

    pub fn saved(&mut self, path: &Path, kind: pureoffice_opc::FileKind) -> Result<(), String> {
        let output_encrypted=self.output_password(kind).is_some();
        let identity = File::open(path).and_then(|file| Self::identity(path, &file)).map_err(|e| {
            self.ambiguous_save = true;
            crate::localized_format!("文件已写入，但无法确认其身份：{}", "The file was written, but its identity could not be verified: {}", e)
        })?;
        if output_encrypted {
            if !self.protected_files.contains(&identity) { self.protected_files.push(identity); }
            self.sensitive = true;
        } else if self.password.as_deref().is_none_or(str::is_empty) {
            self.sensitive = false;
        }
        self.ambiguous_save = false;
        Ok(())
    }

    fn identity(path: &Path, file: &File) -> io::Result<FileIdentity> { FileIdentity::from_file(path, file) }
}

pub fn has_cfb_signature(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut signature = [0; 8];
    Ok(file.read(&mut signature)? == signature.len() && &signature == CFB_SIGNATURE)
}

pub fn read(path: &Path) -> io::Result<OpenedBytes> {
    std::fs::read(path).map(|bytes| OpenedBytes { bytes: Arc::new(bytes), protected_origin: None, kind: None })
}

/// Read only CFB containers on the worker that probes an open path. The
/// identity and bytes come from the same open file handle.
pub fn encrypted_candidate_cancellable(path: &Path,cancelled:&AtomicBool) -> io::Result<Option<EncryptedSource>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut signature = [0; 8];
    let read = file.read(&mut signature)?;
    if read != signature.len() || &signature != CFB_SIGNATURE { return Ok(None); }
    if len > MAX_ENCRYPTED_CONTAINER_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "encrypted container exceeds the 576 MiB limit"));
    }
    if cancelled.load(Ordering::Relaxed) { return Err(io::Error::new(io::ErrorKind::Interrupted,"encrypted open cancelled")); }
    let identity = FileIdentity::from_file(path, &file)?;
    file.seek(SeekFrom::Start(0))?;
    let capacity = usize::try_from(len).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "container length is not representable"))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(capacity).map_err(|e| io::Error::other(format!("cannot allocate encrypted container: {e}")))?;
    let mut reader=(&mut file).take(MAX_ENCRYPTED_CONTAINER_BYTES+1);
    let mut chunk=[0u8;64*1024];
    loop {
        if cancelled.load(Ordering::Relaxed) { return Err(io::Error::new(io::ErrorKind::Interrupted,"encrypted open cancelled")); }
        let n=reader.read(&mut chunk)?; if n==0 {break;}
        bytes.try_reserve(n).map_err(|e|io::Error::other(format!("cannot allocate encrypted container: {e}")))?;
        bytes.extend_from_slice(&chunk[..n]);
    }
    if bytes.len() as u64 > MAX_ENCRYPTED_CONTAINER_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "encrypted container exceeds the 576 MiB limit"));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if pureoffice_opc::sniff(&bytes, ext) != pureoffice_opc::FileKind::EncryptedOoxml { return Ok(None); }
    Ok(Some(EncryptedSource { bytes: Arc::new(bytes), identity }))
}

pub fn seal(bytes: Vec<u8>, password: Option<&str>) -> Vec<u8> {
    match password {
        Some(p) if !p.is_empty() => pureoffice_opc::crypto::encrypt(&bytes, p),
        _ => bytes,
    }
}

pub fn opened_note() -> &'static str {
    crate::settings::tr("已用密码解密打开。未设置保存密码时请使用“另存为”创建未加密副本；原加密文件不会被覆盖。敏感内容不会自动恢复。", "Opened with a password. Without a save password, use Save As to create an unencrypted copy; the encrypted original is not overwritten. Sensitive content is not automatically recovered.")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Temp { fn new() -> Self { Self(std::env::temp_dir().join(format!("pureoffice-crypt-{}", uuid::Uuid::new_v4()))) } }
    impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn file_identity_matches_the_open_file_and_rejects_a_distinct_file() {
        let dir = Temp::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let source = dir.0.join("source.docx");
        let other = dir.0.join("other.docx");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&other, b"other").unwrap();
        let file = File::open(&source).unwrap();
        let id = FileIdentity::from_file(&source, &file).unwrap();
        assert!(id.matches_path(&source).unwrap());
        assert!(!id.matches_path(&other).unwrap());
        assert!(matches!(id.matches_path(&dir.0.join("new.docx")), Ok(false)));
    }

    #[cfg(unix)]
    #[test]
    fn file_identity_detects_hard_link_and_symlink_aliases() {
        use std::os::unix::fs::symlink;
        let dir = Temp::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let source = dir.0.join("source.docx");
        let hard = dir.0.join("hard.docx");
        let symbolic = dir.0.join("symbolic.docx");
        std::fs::write(&source, b"source").unwrap();
        std::fs::hard_link(&source, &hard).unwrap();
        symlink(&source, &symbolic).unwrap();
        let file = File::open(&source).unwrap();
        let id = FileIdentity::from_file(&source, &file).unwrap();
        assert!(id.matches_path(&hard).unwrap());
        assert!(id.matches_path(&symbolic).unwrap());
        let state=ProtectionState::opened(Some(id));
        assert!(state.authorize_save(&hard,pureoffice_opc::FileKind::Docx).is_err());
        assert!(state.authorize_save(&symbolic,pureoffice_opc::FileKind::Docx).is_err());
    }

    #[test]
    fn protected_origin_and_recovery_state_survive_plaintext_copy() {
        let dir=Temp::new(); std::fs::create_dir_all(&dir.0).unwrap();
        let source=dir.0.join("source.docx"); let copy=dir.0.join("copy.docx"); let encrypted=dir.0.join("encrypted.docx");
        std::fs::write(&source,b"encrypted source").unwrap();
        let id=FileIdentity::from_file(&source,&File::open(&source).unwrap()).unwrap();
        let mut state=ProtectionState::opened(Some(id));
        assert!(state.sensitive()&&!state.encrypted());
        assert!(state.authorize_save(&source,pureoffice_opc::FileKind::Docx).is_err());
        state.set_password(Some("synthetic-test-password".into()));
        assert!(state.authorize_save(&source,pureoffice_opc::FileKind::Docx).is_ok());
        assert!(state.authorize_save(&source,pureoffice_opc::FileKind::Txt).is_err());
        assert_eq!(state.output_password(pureoffice_opc::FileKind::Docx),Some("synthetic-test-password"));
        assert_eq!(state.output_password(pureoffice_opc::FileKind::Txt),None);
        state.set_password(None);
        assert!(state.sensitive());
        std::fs::write(&copy,b"plaintext copy").unwrap();
        state.authorize_save(&copy,pureoffice_opc::FileKind::Docx).unwrap(); state.saved(&copy,pureoffice_opc::FileKind::Docx).unwrap();
        assert!(!state.sensitive());
        assert!(state.authorize_save(&source,pureoffice_opc::FileKind::Docx).is_err());
        state.set_password(Some("synthetic-test-password".into()));
        std::fs::write(&encrypted,b"encrypted copy").unwrap();
        state.saved(&encrypted,pureoffice_opc::FileKind::Docx).unwrap();
        assert!(state.sensitive());
        state.set_password(None);
        assert!(state.authorize_save(&source,pureoffice_opc::FileKind::Docx).is_err());
        assert!(state.authorize_save(&encrypted,pureoffice_opc::FileKind::Docx).is_err());
    }

    #[test]
    fn protection_state_debug_redacts_password() {
        let mut state=ProtectionState::default();
        state.set_password(Some("synthetic-debug-password".into()));
        let output=format!("{state:?}");
        assert!(!output.contains("synthetic-debug-password"));
        assert!(output.contains("[REDACTED]"));
    }

    #[test]
    fn failed_atomic_write_does_not_clear_protection() {
        let dir=Temp::new(); std::fs::create_dir_all(&dir.0).unwrap();
        let source=dir.0.join("source.docx"); std::fs::write(&source,b"source").unwrap();
        let id=FileIdentity::from_file(&source,&File::open(&source).unwrap()).unwrap();
        let state=ProtectionState::opened(Some(id));
        assert!(state.authorize_save(&dir.0,pureoffice_opc::FileKind::Docx).is_ok());
        assert!(pureoffice_core::store::write_atomic(&dir.0,b"failed save").is_err());
        assert!(state.sensitive());
        assert!(state.authorize_save(&source,pureoffice_opc::FileKind::Docx).is_err());
    }

    #[test]
    fn encrypted_file_probe_honors_cancellation_before_buffering() {
        let dir=Temp::new(); std::fs::create_dir_all(&dir.0).unwrap();
        let path=dir.0.join("cancelled.docx");
        std::fs::write(&path,CFB_SIGNATURE).unwrap();
        let cancelled=AtomicBool::new(true);
        assert_eq!(encrypted_candidate_cancellable(&path,&cancelled).unwrap_err().kind(),io::ErrorKind::Interrupted);
    }
}
