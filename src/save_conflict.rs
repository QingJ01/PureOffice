use std::fs::{self,File,Metadata};
use std::io::{self,Read};
use std::path::Path;
use std::time::SystemTime;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) struct FileFingerprint {
    modified: SystemTime,
    size: u64,
}

impl FileFingerprint {
    fn from_metadata(metadata:&Metadata)->Option<Self> {
        Some(Self {modified:metadata.modified().ok()?,size:metadata.len()})
    }

    pub(crate) fn from_file(file:&File)->Option<Self> {
        Self::from_metadata(&file.metadata().ok()?)
    }
}

pub(crate) fn read_file(path:&Path)->io::Result<(Vec<u8>,Option<FileFingerprint>)> {
    let mut file=File::open(path)?;
    let fingerprint=FileFingerprint::from_file(&file);
    let mut bytes=Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok((bytes,fingerprint))
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum DiskVersion { Present(FileFingerprint), Missing, Unknown }

impl DiskVersion {
    fn read(path:&Path)->Self {
        match fs::metadata(path) {
            Ok(metadata)=>FileFingerprint::from_metadata(&metadata).map_or(Self::Unknown,Self::Present),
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
        Ok(fs::metadata(path).ok().and_then(|metadata|FileFingerprint::from_metadata(&metadata)))
    }
}
