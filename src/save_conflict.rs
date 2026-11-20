use sha2::{Digest,Sha256};
use std::fs::{self,File};
use std::io;
use std::path::Path;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct FileFingerprint {
    digest: [u8;32],
    size: u64,
}

impl FileFingerprint {
    pub(crate) fn from_bytes(bytes:&[u8])->Self {
        Self {digest:Sha256::digest(bytes).into(),size:bytes.len() as u64}
    }

    fn read(path:&Path)->io::Result<Self> {
        let mut file=File::open(path)?;
        let mut hasher=Sha256::new();
        let size=io::copy(&mut file,&mut hasher)?;
        Ok(Self {digest:hasher.finalize().into(),size})
    }
}

pub(crate) fn read_file(path:&Path)->io::Result<(Vec<u8>,FileFingerprint)> {
    let bytes=fs::read(path)?;
    let fingerprint=FileFingerprint::from_bytes(&bytes);
    Ok((bytes,fingerprint))
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum DiskVersion { Present(FileFingerprint), Missing, Unknown }

impl DiskVersion {
    fn read(path:&Path)->Self {
        match FileFingerprint::read(path) {
            Ok(fingerprint)=>Self::Present(fingerprint),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Self::Missing,
            Err(_)=>Self::Unknown,
        }
    }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct SaveTarget(Option<DiskVersion>);

impl SaveTarget {
    pub(crate) fn check(current:Option<&Path>,baseline:Option<FileFingerprint>,target:&Path)->(bool,Self) {
        let same_path=current.is_some_and(|path| {
            path==target || path.canonicalize().ok().is_some_and(|canonical|target.canonicalize().is_ok_and(|to|to==canonical))
        });
        if !same_path {return (false,Self(None));}
        let disk=DiskVersion::read(target);
        (baseline.map(DiskVersion::Present)!=Some(disk),Self(Some(disk)))
    }

    pub(crate) fn write(self,path:&Path,bytes:&[u8])->anyhow::Result<Option<FileFingerprint>> {
        if let Some(expected)=self.0
            && (expected==DiskVersion::Unknown||DiskVersion::read(path)!=expected) {
            anyhow::bail!("{}",crate::settings::tr(
                "无法确认磁盘上的文件版本，未写入。请重试保存或另存为。",
                "The file version on disk could not be verified. Nothing was written. Try saving again or use Save As."));
        }
        pureoffice_core::store::write_atomic(path,bytes)?;
        Ok(Some(FileFingerprint::from_bytes(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rewrite_with_unchanged_size_and_mtime() {
        let path=std::env::temp_dir().join(format!("pureoffice-save-{}",uuid::Uuid::new_v4()));
        fs::write(&path,b"opened").unwrap();
        let (_,baseline)=read_file(&path).unwrap();
        let before=fs::metadata(&path).unwrap();
        fs::write(&path,b"edited").unwrap();
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(before.modified().unwrap()).unwrap();
        let after=fs::metadata(&path).unwrap();
        let (conflict,_)=SaveTarget::check(Some(&path),Some(baseline),&path);
        fs::remove_file(&path).unwrap();
        assert_eq!(before.len(),after.len());
        assert_eq!(before.modified().unwrap(),after.modified().unwrap());
        assert!(conflict);
    }

    #[test]
    fn successful_write_returns_the_fingerprint_of_the_saved_bytes() {
        let path=std::env::temp_dir().join(format!("pureoffice-save-{}",uuid::Uuid::new_v4()));
        let bytes=b"saved document";
        let (conflict,target)=SaveTarget::check(None,None,&path);
        assert!(!conflict);
        let baseline=target.write(&path,bytes).unwrap();
        assert_eq!(baseline,Some(FileFingerprint::from_bytes(bytes)));
        let (conflict,_)=SaveTarget::check(Some(&path),baseline,&path);
        assert!(!conflict);
        fs::write(&path,b"external edit!").unwrap();
        let (conflict,_)=SaveTarget::check(Some(&path),baseline,&path);
        fs::remove_file(&path).unwrap();
        assert!(conflict);
    }
}
