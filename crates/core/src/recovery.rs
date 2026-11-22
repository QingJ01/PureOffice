//! One atomic record contains both the snapshot and its metadata.
use std::path::{Path, PathBuf};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const RECORD_MAGIC: &[u8;8] = b"PORECOVR";
const RECORD_VERSION: u8 = 1;
const RECORD_DIGEST_LEN: usize = 32;
const RECORD_HEADER_LEN: usize = RECORD_MAGIC.len() + 1 + 8;

// Version 1 covers its header, metadata and payload with SHA-256. Readers also
// accept the prior length-prefixed record and legacy .json/.bak pairs.

pub struct WriterRecovery {
    pub doc: crate::model::Document,
    pub page: crate::page::PageSetup,
    pub source: Option<pureoffice_opc::Package>,
}

#[derive(Serialize,Deserialize)]
struct WriterMeta { version: u32, page: crate::page::PageSetup }

pub fn writer_snapshot(doc: &crate::model::Document, page: &crate::page::PageSetup, source: Option<&pureoffice_opc::Package>) -> Option<Vec<u8>> {
    page.validate_paper_size().ok()?;
    let mut pkg=pureoffice_opc::Package::new();
    pkg.put("document.xml",crate::docxml::serialize(doc),None);
    pkg.put("writer-recovery.json",serde_json::to_vec(&WriterMeta { version:2,page:page.clone() }).ok()?,Some("application/json"));
    if let Some(source)=source { pkg.put("source.zip",source.write_checked().ok()?,Some("application/zip")); }
    pkg.write_checked().ok()
}

pub fn read_writer(bytes: &[u8]) -> Result<WriterRecovery> {
    let pkg=pureoffice_opc::Package::read(bytes)?;
    let meta:WriterMeta=serde_json::from_slice(pkg.get("writer-recovery.json").ok_or_else(||anyhow::anyhow!("Missing writer recovery metadata"))?)?;
    ensure!(matches!(meta.version,1|2),"Unsupported writer recovery version");
    let xml=pkg.text("document.xml").ok_or_else(||anyhow::anyhow!("Missing writer document"))?;
    let mut doc=crate::docxml::parse(&xml)?;
    let source=pkg.get("source.zip").map(pureoffice_opc::Package::read).transpose()?;
    if let Some(source)=&source { ensure!(source.main_part().is_some(),"Invalid original Word package"); }
    let mut page=meta.page;
    if meta.version==1 && let Some(source)=&source { crate::docx::hydrate_legacy_first_stories(&mut doc,&mut page,source); }
    Ok(WriterRecovery { doc,page,source })
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BackupMeta {
    pub id: String,
    pub title: String,
    pub path: Option<PathBuf>,
    pub saved_at: u64,
    #[serde(default)]
    pub kind: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

pub fn write(dir: &Path, meta: &BackupMeta, bytes: &[u8]) -> Result<()> {
    ensure!(valid_id(&meta.id), "Invalid recovery id");
    let json = serde_json::to_vec(meta)?;
    let mut record = Vec::with_capacity(RECORD_HEADER_LEN + json.len() + bytes.len() + RECORD_DIGEST_LEN);
    record.extend_from_slice(RECORD_MAGIC);
    record.push(RECORD_VERSION);
    record.extend_from_slice(&(json.len() as u64).to_le_bytes());
    record.extend_from_slice(&json);
    record.extend_from_slice(bytes);
    let digest=Sha256::digest(&record);
    record.extend_from_slice(&digest);
    std::fs::create_dir_all(dir)?;
    crate::store::write_atomic(&dir.join(format!("{}.recovery", meta.id)), &record)
}

fn read_record(path: &Path) -> Result<(BackupMeta, Vec<u8>)> {
    let bytes = std::fs::read(path)?;
    if bytes.starts_with(RECORD_MAGIC) { return read_versioned_record(path, &bytes); }
    read_legacy_record(path, &bytes)
}

fn read_versioned_record(path: &Path, bytes: &[u8]) -> Result<(BackupMeta, Vec<u8>)> {
    ensure!(bytes.len() >= RECORD_HEADER_LEN + RECORD_DIGEST_LEN, "Truncated recovery record");
    ensure!(bytes[RECORD_MAGIC.len()] == RECORD_VERSION, "Unsupported recovery record version");
    let metadata_len = usize::try_from(u64::from_le_bytes(bytes[RECORD_MAGIC.len()+1..RECORD_HEADER_LEN].try_into()?))?;
    let metadata_end = RECORD_HEADER_LEN.checked_add(metadata_len).ok_or_else(|| anyhow::anyhow!("Recovery metadata length overflow"))?;
    let digest_at = bytes.len() - RECORD_DIGEST_LEN;
    ensure!(metadata_end <= digest_at, "Truncated recovery metadata");
    let digest = Sha256::digest(&bytes[..digest_at]);
    ensure!(digest[..] == bytes[digest_at..], "Recovery record integrity check failed");
    let meta: BackupMeta = serde_json::from_slice(&bytes[RECORD_HEADER_LEN..metadata_end])?;
    ensure!(valid_id(&meta.id) && path.file_stem().and_then(|s| s.to_str()) == Some(&meta.id), "Invalid recovery id");
    Ok((meta, bytes[metadata_end..digest_at].to_vec()))
}

fn read_legacy_record(path: &Path, bytes: &[u8]) -> Result<(BackupMeta, Vec<u8>)> {
    ensure!(bytes.len() >= 8, "Truncated recovery record");
    let len = u64::from_le_bytes(bytes[..8].try_into()?);
    ensure!(len <= (bytes.len() - 8) as u64, "Truncated recovery metadata");
    let end = 8 + len as usize;
    let meta: BackupMeta = serde_json::from_slice(&bytes[8..end])?;
    ensure!(valid_id(&meta.id) && path.file_stem().and_then(|s| s.to_str()) == Some(&meta.id), "Invalid recovery id");
    Ok((meta, bytes[end..].to_vec()))
}

pub fn read(dir: &Path, id: &str) -> Result<Vec<u8>> {
    ensure!(valid_id(id), "Invalid recovery id");
    let path = dir.join(format!("{id}.recovery"));
    if path.exists() { return Ok(read_record(&path)?.1); }
    Ok(std::fs::read(dir.join(format!("{id}.bak")))?)
}

pub fn list(dir: &Path) -> Vec<BackupMeta> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut metas = vec![];
    for entry in entries.flatten() {
        let path = entry.path();
        match path.extension().and_then(|s| s.to_str()) {
            Some("recovery") => if let Ok((meta, _)) = read_record(&path) { metas.push(meta); },
            Some("json") => {
                if let Ok(bytes) = std::fs::read(&path)
                    && let Ok(meta) = serde_json::from_slice::<BackupMeta>(&bytes)
                    && valid_id(&meta.id)
                    && path.file_stem().and_then(|s| s.to_str()) == Some(&meta.id)
                    && dir.join(format!("{}.bak", meta.id)).is_file()
                    && !dir.join(format!("{}.recovery", meta.id)).exists() { metas.push(meta); }
            }
            _ => {}
        }
    }
    metas.sort_by_key(|m| std::cmp::Reverse(m.saved_at));
    metas
}

pub fn discard(dir: &Path, id: &str) -> std::io::Result<()> {
    if !valid_id(id) { return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid recovery id")); }
    for ext in ["recovery", "json", "bak"] {
        match std::fs::remove_file(dir.join(format!("{id}.{ext}"))) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn deterministic_part(len:usize,mut state:u64)->Vec<u8>{
        let mut bytes=Vec::with_capacity(len);
        for _ in 0..len {
            state^=state<<13;state^=state>>7;state^=state<<17;
            bytes.push(state as u8);
        }
        bytes
    }

    #[test]
    fn writer_recovery_keeps_page_setup_and_macro_source() {
        let doc=crate::model::Document { blocks:vec![crate::model::Block::text("Recovered text")],..Default::default() };
        let page=crate::page::PageSetup { portrait:false, custom_paper_mm:Some((210.12345,297.543_2)),..Default::default() };
        let mut source=pureoffice_opc::Package::read(&crate::docx::export(&doc,&Default::default()).bytes).unwrap();
        source.put("word/vbaProject.bin",vec![1,2,3],Some("application/vnd.ms-office.vbaProject"));
        let bytes=writer_snapshot(&doc,&page,Some(&source)).unwrap(); let restored=read_writer(&bytes).unwrap();
        assert_eq!(crate::docxml::serialize(&restored.doc),crate::docxml::serialize(&doc)); assert_eq!(restored.page,page);
        assert_eq!(restored.source.unwrap().get("word/vbaProject.bin"),Some(&[1,2,3][..]));
        assert!(read_writer(b"invalid").is_err());
        let mut pkg=pureoffice_opc::Package::read(&bytes).unwrap(); pkg.put("writer-recovery.json",br#"{"version":3}"#.to_vec(),None); assert!(read_writer(&pkg.write()).is_err());
    }

    #[test]
    fn writer_recovery_rejects_invalid_custom_page_setup() {
        let doc = crate::model::Document::default();
        let page = crate::page::PageSetup { custom_paper_mm: Some((0., 200.)), ..Default::default() };
        assert!(writer_snapshot(&doc, &page, None).is_none());
    }

    #[test]
    fn writer_snapshot_rejects_oversized_valid_multipart_source() {
        let doc=crate::model::Document { blocks:vec![crate::model::Block::text("Recovered text")],..Default::default() };
        let page=crate::page::PageSetup::default();
        let original=crate::docx::export(&doc,&Default::default()).bytes;
        let mut source=pureoffice_opc::Package::read(&original).unwrap();
        let part_bytes=33*1024*1024;
        source.put("word/media/budget-a.bin",deterministic_part(part_bytes,0x1234_5678_9abc_def1),Some("application/octet-stream"));
        source.put("word/media/budget-b.bin",deterministic_part(part_bytes,0xfedc_ba98_7654_3211),Some("application/octet-stream"));
        assert!(source.parts.iter().all(|(_,bytes)|bytes.len()<64*1024*1024));
        {
            let archive=source.write();
            assert!(archive.len()>64*1024*1024&&archive.len()<256*1024*1024);
            let reopened=pureoffice_opc::Package::read(&archive).unwrap();
            assert!(reopened.main_part().is_some());
        }

        let snapshot=writer_snapshot(&doc,&page,Some(&source));
        if let Some(bytes)=snapshot.as_ref() {
            assert!(matches!(pureoffice_opc::ValidatedZip::new(bytes),Err(pureoffice_opc::Error::Limit {kind:pureoffice_opc::LimitKind::PartBytes,..})));
            assert!(read_writer(bytes).is_err());
        }
        assert!(snapshot.is_none(),"oversized source archive must not produce a recovery snapshot");
    }

    #[test]
    fn writer_snapshot_rejects_single_oversized_source_part() {
        let doc=crate::model::Document { blocks:vec![crate::model::Block::text("Recovered text")],..Default::default() };
        let page=crate::page::PageSetup::default();
        let original=crate::docx::export(&doc,&Default::default()).bytes;
        let mut source=pureoffice_opc::Package::read(&original).unwrap();
        let part_size=pureoffice_opc::ZipLimits::default().max_part_bytes as usize+1;
        source.put("word/media/repetitive.bin",vec![0x5a;part_size],Some("application/octet-stream"));

        let source_zip=source.write();
        assert!(source_zip.len()<pureoffice_opc::ZipLimits::default().max_part_bytes as usize);
        assert!(matches!(pureoffice_opc::ValidatedZip::new(&source_zip),Err(pureoffice_opc::Error::Limit {kind:pureoffice_opc::LimitKind::PartBytes,..})));

        let mut unchecked_outer=pureoffice_opc::Package::new();
        unchecked_outer.put("document.xml",crate::docxml::serialize(&doc),None);
        unchecked_outer.put("writer-recovery.json",serde_json::to_vec(&WriterMeta { version:1,page:page.clone() }).unwrap(),Some("application/json"));
        unchecked_outer.put("source.zip",source_zip,Some("application/zip"));
        let unchecked_outer=unchecked_outer.write();
        assert!(pureoffice_opc::Package::read(&unchecked_outer).is_ok());
        assert!(read_writer(&unchecked_outer).is_err());
        assert!(writer_snapshot(&doc,&page,Some(&source)).is_none());
    }

    struct Temp(PathBuf);
    impl Temp { fn new() -> Self { Self(std::env::temp_dir().join(format!("pureoffice-recovery-{}", uuid::Uuid::new_v4()))) } }
    impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    fn meta() -> BackupMeta { BackupMeta { id: uuid::Uuid::new_v4().to_string(), title: "未保存".into(), path: None, saved_at: 1, kind: "md".into() } }
    #[test]
    fn recovery_atomic_round_trip_and_empty_document() {
        let dir = Temp::new(); let m = meta();
        write(&dir.0, &m, b"first").unwrap();
        write(&dir.0, &m, b"").unwrap();
        assert_eq!(list(&dir.0).len(), 1);
        assert_eq!(read(&dir.0, &m.id).unwrap(), b"");
        discard(&dir.0, &m.id).unwrap();
        assert!(list(&dir.0).is_empty());
    }

    #[test]
    fn recovery_record_corruption_is_detected_without_changing_files() {
        let dir=Temp::new();let healthy=meta();let damaged=meta();
        write(&dir.0,&healthy,b"healthy adjacent backup").unwrap();
        write(&dir.0,&damaged,"valid UTF-8 payload — recovery snapshot".as_bytes()).unwrap();
        let path=dir.0.join(format!("{}.recovery",damaged.id));
        let original=std::fs::read(&path).unwrap();
        let metadata_end=RECORD_HEADER_LEN+u64::from_le_bytes(original[RECORD_MAGIC.len()+1..RECORD_HEADER_LEN].try_into().unwrap()) as usize;
        let payload_end=original.len()-RECORD_DIGEST_LEN;
        let title=original[RECORD_HEADER_LEN..metadata_end].windows(b"\"title\":\"".len()).position(|w|w==b"\"title\":\"").unwrap();
        let mut metadata_flip=original.clone();metadata_flip[RECORD_HEADER_LEN+title+b"\"title\":\"".len()]^=1;
        let mut payload_flip=original.clone();payload_flip[metadata_end]^=1;
        assert!(std::str::from_utf8(&payload_flip[metadata_end..payload_end]).is_ok());
        let mut header_flip=original.clone();header_flip[0]^=1;
        let mut digest_flip=original.clone();*digest_flip.last_mut().unwrap()^=1;
        let truncations=[
            original[..RECORD_MAGIC.len()-1].to_vec(),
            original[..RECORD_HEADER_LEN-1].to_vec(),
            original[..metadata_end-1].to_vec(),
            original[..metadata_end+2].to_vec(),
            original[..original.len()-1].to_vec(),
        ];
        for corrupt in [vec![metadata_flip,payload_flip,header_flip,digest_flip],truncations.to_vec()].into_iter().flatten() {
            std::fs::write(&path,&corrupt).unwrap();
            assert!(read(&dir.0,&damaged.id).is_err());
            assert_eq!(std::fs::read(&path).unwrap(),corrupt);
            assert_eq!(read(&dir.0,&healthy.id).unwrap(),b"healthy adjacent backup");
            assert!(list(&dir.0).iter().any(|entry|entry.id==healthy.id));
            assert!(!list(&dir.0).iter().any(|entry|entry.id==damaged.id));
        }
    }

    #[test]
    fn recovery_preserves_component_kind_labels() {
        let dir=Temp::new();
        let kinds=["writer-recovery","xlsx","xlsm","pptx","pptm","pdf","md-recovery"];
        for (i,kind) in kinds.into_iter().enumerate() {
            let mut m=meta();m.kind=kind.into();m.saved_at=i as u64;
            write(&dir.0,&m,kind.as_bytes()).unwrap();
        }
        let entries=list(&dir.0);
        assert_eq!(entries.len(),kinds.len());
        for entry in entries {
            assert!(kinds.contains(&entry.kind.as_str()));
            assert_eq!(read(&dir.0,&entry.id).unwrap(),entry.kind.as_bytes());
        }
    }

    #[test]
    fn writer_recovery_round_trips_tracking_settings() {
        let doc = crate::model::Document { blocks: vec![crate::model::Block::text("前旧后")], ..Default::default() };
        let mut core = crate::editor::core::Core::new(doc);
        let id = core.doc.blocks[0].id;
        let author = "本地 <恢复> & 作者";
        assert!(core.set_tracking(true, author));
        core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(id, 3), head: crate::editor::core::Pos::new(id, 6) };
        core.replace_in_block(id, 3..6, "新");
        let expected: Vec<_> = core.text_of(id).unwrap().spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        let bytes = writer_snapshot(&core.doc, &crate::page::PageSetup::default(), None).unwrap();
        let restored = read_writer(&bytes).unwrap();
        assert_eq!(restored.doc.tracking, core.doc.tracking);
        assert_eq!(restored.doc.blocks[0].text.spans().filter_map(|(_, m)| m.tracked.clone()).collect::<Vec<_>>(), expected);
    }
    #[test]
    fn recovery_legacy_and_corruption() {
        let dir = Temp::new(); std::fs::create_dir_all(&dir.0).unwrap(); let m = meta();
        std::fs::write(dir.0.join(format!("{}.json", m.id)), serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(list(&dir.0).is_empty());
        std::fs::write(dir.0.join(format!("{}.bak", m.id)), b"legacy").unwrap();
        assert_eq!(read(&dir.0, &m.id).unwrap(), b"legacy");
        assert_eq!(list(&dir.0).len(), 1);
        let json=serde_json::to_vec(&m).unwrap();let mut framed=Vec::new();
        framed.extend_from_slice(&(json.len() as u64).to_le_bytes());framed.extend_from_slice(&json);framed.extend_from_slice(b"legacy framed");
        std::fs::write(dir.0.join(format!("{}.recovery",m.id)),framed).unwrap();
        assert_eq!(read(&dir.0,&m.id).unwrap(),b"legacy framed");
        assert_eq!(list(&dir.0).len(),1);
        write(&dir.0, &m, b"new").unwrap();
        assert_eq!(list(&dir.0).len(), 1);
        assert_eq!(read(&dir.0, &m.id).unwrap(), b"new");
        std::fs::write(dir.0.join("broken.recovery"), [255; 8]).unwrap();
        assert_eq!(list(&dir.0).len(), 1);
        assert!(read(&dir.0, "../outside").is_err());
    }

    #[test]
    fn discard_removes_only_the_named_backup_and_reports_failures() {
        let dir=Temp::new(); let protected=meta(); let unrelated=meta();
        write(&dir.0,&protected,b"plaintext protected snapshot").unwrap();
        write(&dir.0,&unrelated,b"ordinary snapshot").unwrap();
        discard(&dir.0,&protected.id).unwrap();
        let remaining=list(&dir.0);
        assert_eq!(remaining.len(),1); assert_eq!(remaining[0].id,unrelated.id);
        assert!(discard(&dir.0,"../unrelated").is_err());
    }

    #[test]
    fn discard_reports_filesystem_failure_for_backup_path() {
        let dir=Temp::new(); let m=meta();
        std::fs::create_dir_all(dir.0.join(format!("{}.recovery",m.id))).unwrap();
        assert!(discard(&dir.0,&m.id).is_err());
        assert!(dir.0.join(format!("{}.recovery",m.id)).is_dir());
    }
}
