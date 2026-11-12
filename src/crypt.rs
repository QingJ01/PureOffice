//! Password-protected documents in the app: the shell decrypts an
//! encrypted OOXML file after asking for its password and parks the plain
//! bytes here; the component's open reads them through [`read`] instead of
//! the disk. Saving seals the bytes again only when the document has a
//! password set (标题栏 › 加密). A document opened with a password saves
//! unencrypted unless the user sets one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static PENDING: Mutex<Option<HashMap<PathBuf, Vec<u8>>>> = Mutex::new(None);

/// Hand the decrypted bytes of `path` to the next [`read`] of it.
pub fn park(path: &Path, bytes: Vec<u8>) {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), bytes);
}

/// The file's bytes, and whether they came from a decrypted file.
pub fn read(path: &Path) -> std::io::Result<(Vec<u8>, bool)> {
    if let Some(b) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(path)) {
        return Ok((b, true));
    }
    std::fs::read(path).map(|b| (b, false))
}

/// `bytes` encrypted with `password` when there is one.
pub fn seal(bytes: Vec<u8>, password: Option<&str>) -> Vec<u8> {
    match password {
        Some(p) if !p.is_empty() => pureoffice_opc::crypto::encrypt(&bytes, p),
        _ => bytes,
    }
}

/// The note a component shows after opening a decrypted file.
pub fn opened_note() -> &'static str {
    crate::settings::tr("已用密码打开。保存时默认不加密；需要加密请点标题栏的锁形按钮设置密码。", "Opened with a password. It saves unencrypted by default; to encrypt it, set a password with the lock button in the title bar.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn parked_bytes_are_read_once_then_the_disk() {
        let dir = std::env::temp_dir().join(format!("pureoffice-crypt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.docx");
        std::fs::write(&p, b"disk").unwrap();
        super::park(&p, b"plain".to_vec());
        assert_eq!(super::read(&p).unwrap(), (b"plain".to_vec(), true));
        assert_eq!(super::read(&p).unwrap(), (b"disk".to_vec(), false));
        let sealed = super::seal(b"PK zip".to_vec(), Some("pw"));
        assert_eq!(pureoffice_opc::crypto::decrypt(&sealed, "pw").unwrap(), b"PK zip");
        assert_eq!(super::seal(b"x".to_vec(), None), b"x");
        let _ = std::fs::remove_dir_all(dir);
    }
}
