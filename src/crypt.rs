//! Password-protected OOXML opens and saves.

use crate::save_conflict::FileFingerprint;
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
        // A folder is never the protected file (Windows can't open one as a file).
        if path.is_dir() { return Ok(false); }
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
    pub fingerprint: Option<FileFingerprint>,
    pub protected_origin: Option<FileIdentity>,
    pub kind: Option<pureoffice_opc::FileKind>,
}

#[derive(Debug)]
pub struct EncryptedSource {
    pub bytes: Arc<Vec<u8>>,
    pub identity: FileIdentity,
    pub fingerprint: Option<FileFingerprint>,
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

    /// The file at `path`, just written.
    pub fn identify(path: &Path) -> io::Result<FileIdentity> { File::open(path).and_then(|file| Self::identity(path, &file)) }

    /// A copy was written, with the password it had when it was taken.
    pub fn saved(&mut self, identity: io::Result<FileIdentity>, output_encrypted: bool) -> Result<(), String> {
        let identity = identity.map_err(|e| {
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

fn read_prefix(reader:&mut impl Read,prefix:&mut [u8])->io::Result<usize> {
    let mut filled=0;
    while filled<prefix.len() {
        match reader.read(&mut prefix[filled..]) {
            Ok(0)=>break,
            Ok(read)=>filled+=read,
            Err(error) if error.kind()==io::ErrorKind::Interrupted=>continue,
            Err(error)=>return Err(error),
        }
    }
    Ok(filled)
}

fn zip_input_limit_error(limit:u64,actual:u64)->io::Error {
    io::Error::new(io::ErrorKind::InvalidData,pureoffice_opc::Error::Limit {
        kind:pureoffice_opc::LimitKind::InputBytes,limit,actual,
    })
}

fn bounded_growth_target(current:usize,required:usize,limit:usize)->Option<usize> {
    if required>limit { return None; }
    let doubled=current.checked_mul(2).unwrap_or(limit).min(limit);
    Some(required.max(doubled).min(limit))
}

fn reserve_bounded(bytes:&mut Vec<u8>,required:usize,limit:usize)->io::Result<()> {
    if bytes.capacity()>=required { return Ok(()); }
    let target=bounded_growth_target(bytes.capacity(),required,limit).ok_or_else(||io::Error::new(io::ErrorKind::InvalidData,"buffer capacity limit exceeded"))?;
    let additional=target.checked_sub(bytes.len()).ok_or_else(||io::Error::other("invalid buffer capacity target"))?;
    bytes.try_reserve_exact(additional).map_err(io::Error::other)
}

fn append_zip_bytes(bytes:&mut Vec<u8>,input:&[u8],limit:u64)->io::Result<()> {
    let required=bytes.len().checked_add(input.len()).ok_or_else(||io::Error::other("ZIP input length overflow"))?;
    let required_u64=u64::try_from(required).map_err(io::Error::other)?;
    if required_u64>limit { return Err(zip_input_limit_error(limit,required_u64)); }
    let capacity_limit=usize::try_from(limit).unwrap_or(usize::MAX);
    reserve_bounded(bytes,required,capacity_limit)?;
    bytes.extend_from_slice(input);
    Ok(())
}

fn read_zip_remainder(reader:&mut impl Read,bytes:&mut Vec<u8>,limit:u64)->io::Result<()> {
    let mut buffer=[0u8;8192];
    loop {
        let length=u64::try_from(bytes.len()).map_err(io::Error::other)?;
        let remaining=limit.checked_sub(length).ok_or_else(||zip_input_limit_error(limit,length))?;
        let read_limit=remaining.saturating_add(1).min(buffer.len() as u64) as usize;
        let read=match reader.read(&mut buffer[..read_limit]) {
            Ok(read)=>read,
            Err(error) if error.kind()==io::ErrorKind::Interrupted=>continue,
            Err(error)=>return Err(error),
        };
        if read==0 { break; }
        if read as u64>remaining {
            let allowed=usize::try_from(remaining).map_err(io::Error::other)?;
            append_zip_bytes(bytes,&buffer[..allowed],limit)?;
            return Err(zip_input_limit_error(limit,limit.saturating_add(1)));
        }
        append_zip_bytes(bytes,&buffer[..read],limit)?;
    }
    Ok(())
}

fn read_zip_bounded(reader:&mut impl Read,prefix:&[u8],limit:u64,metadata_len:io::Result<u64>)->io::Result<Vec<u8>> {
    let metadata_len=metadata_len?;
    if metadata_len>limit { return Err(zip_input_limit_error(limit,metadata_len)); }
    let prefix_len=u64::try_from(prefix.len()).map_err(io::Error::other)?;
    if prefix_len>limit { return Err(zip_input_limit_error(limit,prefix_len)); }
    let mut bytes=Vec::new();
    append_zip_bytes(&mut bytes,prefix,limit)?;
    read_zip_remainder(reader,&mut bytes,limit)?;
    Ok(bytes)
}

fn read_header(reader:&mut impl Read,prefix:&[u8],limit:usize)->io::Result<Vec<u8>> {
    let mut bytes=Vec::new();
    let prefix=&prefix[..prefix.len().min(limit)];
    reserve_bounded(&mut bytes,prefix.len(),limit)?;
    bytes.extend_from_slice(prefix);
    let mut buffer=[0u8;8192];
    while bytes.len()<limit {
        let read_limit=(limit-bytes.len()).min(buffer.len());
        let read=match reader.read(&mut buffer[..read_limit]) {
            Ok(read)=>read,
            Err(error) if error.kind()==io::ErrorKind::Interrupted=>continue,
            Err(error)=>return Err(error),
        };
        if read==0 { break; }
        let required=bytes.len().checked_add(read).ok_or_else(||io::Error::other("header length overflow"))?;
        reserve_bounded(&mut bytes,required,limit)?;
        bytes.extend_from_slice(&buffer[..read]);
    }
    Ok(bytes)
}

fn read_all_from_prefix(reader:&mut impl Read,prefix:&[u8])->io::Result<Vec<u8>> {
    let mut bytes=Vec::new();
    bytes.extend_from_slice(prefix);
    reader.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn probe(path:&Path)->io::Result<(pureoffice_opc::FileKind,Option<OpenedBytes>)> {
    let mut file=File::open(path)?;
    let mut prefix=[0u8;4];
    let prefix_len=read_prefix(&mut file,&mut prefix)?;
    let ext=path.extension().and_then(|e|e.to_str()).unwrap_or("");
    if pureoffice_opc::is_zip_prefix(&prefix[..prefix_len]) {
        let limit=pureoffice_opc::ZipLimits::default().max_input_bytes;
        let metadata_len=file.metadata().map(|metadata|metadata.len());
        let bytes=read_zip_bounded(&mut file,&prefix[..prefix_len],limit,metadata_len)?;
        let kind=pureoffice_opc::sniff(&bytes,ext);
        let fingerprint=Some(FileFingerprint::from_bytes(&bytes));
        return Ok((kind,Some(OpenedBytes {bytes:Arc::new(bytes),fingerprint,protected_origin:None,kind:Some(kind)})));
    }
    let header=read_header(&mut file,&prefix[..prefix_len],1<<20)?;
    Ok((pureoffice_opc::sniff(&header,ext),None))
}

pub fn read(path: &Path) -> io::Result<OpenedBytes> {
    let mut file=File::open(path)?;
    let mut prefix=[0u8;4];
    let prefix_len=read_prefix(&mut file,&mut prefix)?;
    let ext=path.extension().and_then(|e|e.to_str()).unwrap_or("");
    if pureoffice_opc::is_zip_prefix(&prefix[..prefix_len]) {
        let limit=pureoffice_opc::ZipLimits::default().max_input_bytes;
        let metadata_len=file.metadata().map(|metadata|metadata.len());
        let bytes=read_zip_bounded(&mut file,&prefix[..prefix_len],limit,metadata_len)?;
        let kind=pureoffice_opc::sniff(&bytes,ext);
        let fingerprint=Some(FileFingerprint::from_bytes(&bytes));
        return Ok(OpenedBytes {bytes:Arc::new(bytes),fingerprint,protected_origin:None,kind:Some(kind)});
    }
    let bytes=read_all_from_prefix(&mut file,&prefix[..prefix_len])?;
    let fingerprint=Some(FileFingerprint::from_bytes(&bytes));
    Ok(OpenedBytes {bytes:Arc::new(bytes),fingerprint,protected_origin:None,kind:None})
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
    let fingerprint=Some(FileFingerprint::from_bytes(&bytes));
    Ok(Some(EncryptedSource { bytes: Arc::new(bytes), identity, fingerprint }))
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
    use std::io::Cursor;
    use std::io::Read;
    use std::io::Write;

    struct Temp(PathBuf);
    impl Temp { fn new() -> Self { Self(std::env::temp_dir().join(format!("pureoffice-crypt-{}", uuid::Uuid::new_v4()))) } }
    impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    struct ScriptedReader {
        bytes:Vec<u8>,
        offset:usize,
        max_chunk:usize,
        interrupt_once:bool,
        interruptions:usize,
        fail_at:Option<usize>,
        requests:Vec<(usize,usize)>,
    }

    impl ScriptedReader {
        fn new(bytes:Vec<u8>,max_chunk:usize,interrupt_once:bool,fail_at:Option<usize>)->Self {
            Self {bytes,offset:0,max_chunk,interrupt_once,interruptions:0,fail_at,requests:Vec::new()}
        }
    }

    impl Read for ScriptedReader {
        fn read(&mut self,buffer:&mut [u8])->io::Result<usize> {
            self.requests.push((buffer.len(),self.offset));
            if self.interrupt_once {
                self.interrupt_once=false;
                self.interruptions+=1;
                return Err(io::Error::new(io::ErrorKind::Interrupted,"injected interruption"));
            }
            if self.fail_at.is_some_and(|offset|self.offset>=offset) {
                return Err(io::Error::other("injected read failure"));
            }
            if self.offset==self.bytes.len() { return Ok(0); }
            let available=self.bytes.len()-self.offset;
            let before_error=self.fail_at.map_or(usize::MAX,|offset|offset.saturating_sub(self.offset));
            let read=buffer.len().min(self.max_chunk).min(available).min(before_error);
            if read==0 { return Err(io::Error::other("injected read failure")); }
            buffer[..read].copy_from_slice(&self.bytes[self.offset..self.offset+read]);
            self.offset+=read;
            Ok(read)
        }
    }

    fn input_limit(error:&io::Error)->Option<(u64,u64)> {
        match error.get_ref().and_then(|source|source.downcast_ref::<pureoffice_opc::Error>()) {
            Some(pureoffice_opc::Error::Limit {kind:pureoffice_opc::LimitKind::InputBytes,limit,actual})=>Some((*limit,*actual)),
            _=>None,
        }
    }

    #[test]
    fn zip_reader_accepts_exact_limit_and_rejects_one_extra_byte() {
        let exact=b"PK\x03\x04body";
        let limit=exact.len() as u64;
        let mut reader=Cursor::new(&exact[4..]);
        let bytes=read_zip_bounded(&mut reader,&exact[..4],limit,Ok(limit)).unwrap();
        assert_eq!(bytes.as_slice(),exact);

        let over=b"PK\x03\x04body!";
        let mut reader=Cursor::new(&over[4..]);
        let Err(error)=read_zip_bounded(&mut reader,&over[..4],limit,Ok(limit)) else { panic!("ZIP one byte over the limit was accepted"); };
        assert_eq!(input_limit(&error),Some((limit,limit+1)));
        assert_eq!(reader.position(),limit-4+1);
    }

    #[test]
    fn zip_reader_retries_interrupted_short_reads_and_bounds_each_read() {
        let source=b"PK\x03\x04short reads are ordinary";
        let limit=source.len() as u64;
        let mut reader=ScriptedReader::new(source.to_vec(),2,true,None);
        let mut prefix=[0;4];
        let prefix_len=read_prefix(&mut reader,&mut prefix).unwrap();
        assert_eq!(prefix_len,4);
        let bytes=read_zip_bounded(&mut reader,&prefix[..prefix_len],limit,Ok(limit)).unwrap();
        assert_eq!(bytes.as_slice(),source);
        assert_eq!(reader.interruptions,1);
        assert!(reader.requests.iter().filter(|(_,offset)|*offset>=4).all(|(requested,offset)|*requested<=((limit-*offset as u64+1).min(8192)) as usize));
        assert!(reader.offset as u64<=limit);

        let mut body_reader=ScriptedReader::new(source[4..].to_vec(),2,true,None);
        let mut bytes=source[..4].to_vec();
        read_zip_remainder(&mut body_reader,&mut bytes,limit).unwrap();
        assert_eq!(bytes.as_slice(),source);
        assert_eq!(body_reader.interruptions,1);
        assert_eq!(body_reader.requests[0].1,0);
        assert!(body_reader.offset as u64<=limit-4);
    }

    #[test]
    fn zip_reader_propagates_prefix_metadata_and_body_errors() {
        let mut prefix_reader=ScriptedReader::new(Vec::new(),1,false,Some(0));
        let mut prefix=[0;4];
        let Err(prefix_error)=read_prefix(&mut prefix_reader,&mut prefix) else { panic!("prefix read error was swallowed"); };
        assert_eq!(prefix_error.kind(),io::ErrorKind::Other);

        let mut metadata_reader=Cursor::new(b"body");
        let metadata_error=io::Error::new(io::ErrorKind::PermissionDenied,"injected metadata error");
        let Err(error)=read_zip_bounded(&mut metadata_reader,b"PK\x03\x04",32,Err(metadata_error)) else { panic!("metadata error was swallowed"); };
        assert_eq!(error.kind(),io::ErrorKind::PermissionDenied);
        assert_eq!(metadata_reader.position(),0);

        let mut body_reader=ScriptedReader::new(b"body".to_vec(),2,false,Some(2));
        let mut bytes=b"PK\x03\x04".to_vec();
        let Err(body_error)=read_zip_remainder(&mut body_reader,&mut bytes,32) else { panic!("body read error was swallowed"); };
        assert_eq!(body_error.kind(),io::ErrorKind::Other);
        assert_eq!(bytes.as_slice(),b"PK\x03\x04bo");
    }

    #[test]
    fn zip_reader_allows_metadata_length_mismatches_within_actual_budget() {
        let source=b"PK\x03\x04body";
        for metadata_len in [Ok(1),Ok(16)] {
            let mut reader=Cursor::new(&source[4..]);
            let bytes=read_zip_bounded(&mut reader,&source[..4],16,metadata_len).unwrap();
            assert_eq!(bytes.as_slice(),source);
        }
        let mut reader=Cursor::new(b"body");
        let Err(error)=read_zip_bounded(&mut reader,b"PK\x03\x04",8,Ok(9)) else { panic!("oversized metadata was not rejected"); };
        assert_eq!(input_limit(&error),Some((8,9)));
        assert_eq!(reader.position(),0);
    }

    #[test]
    fn zip_reader_bounds_growth_and_does_not_append_the_probe_byte() {
        assert_eq!(bounded_growth_target(0,4,16),Some(4));
        assert_eq!(bounded_growth_target(4,5,16),Some(8));
        assert_eq!(bounded_growth_target(8,15,16),Some(16));
        assert_eq!(bounded_growth_target(8,17,16),None);
        let mut already_reserved=Vec::with_capacity(16);
        let capacity=already_reserved.capacity();
        reserve_bounded(&mut already_reserved,8,16).unwrap();
        assert_eq!(already_reserved.capacity(),capacity);

        let limit=8;
        let mut bytes=b"PK\x03\x04".to_vec();
        let mut reader=ScriptedReader::new(b"body!".to_vec(),8192,false,None);
        let Err(error)=read_zip_remainder(&mut reader,&mut bytes,limit) else { panic!("over-limit probe was accepted"); };
        assert_eq!(input_limit(&error),Some((limit,limit+1)));
        assert_eq!(bytes.as_slice(),b"PK\x03\x04body");
        assert_eq!(reader.offset,5);
        assert!(reader.requests.iter().all(|(requested,_)|*requested<=5));
    }

    #[test]
    fn probe_uses_only_three_zip_signatures_and_ignores_extensions() {
        let dir=Temp::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        for (index,magic) in [b"PK\x03\x04".as_slice(),b"PK\x05\x06".as_slice(),b"PK\x06\x06".as_slice()].into_iter().enumerate() {
            let path=dir.0.join(format!("renamed-{index}.txt"));
            let mut source=magic.to_vec();
            source.extend_from_slice(b"not a complete archive");
            std::fs::write(&path,&source).unwrap();
            let (kind,opened)=probe(&path).unwrap();
            let Some(opened)=opened else { panic!("ZIP signature was treated as plain input"); };
            assert_eq!(opened.kind,Some(kind));
            assert_eq!(opened.bytes.as_slice(),source.as_slice());
            assert_eq!(kind,pureoffice_opc::sniff(&source,"txt"));
        }

        let path=dir.0.join("not-a-zip.txt");
        let source=b"PK\x01\x02ordinary bytes beyond the ZIP test limit";
        std::fs::write(&path,source).unwrap();
        let (kind,opened)=probe(&path).unwrap();
        assert_eq!(kind,pureoffice_opc::FileKind::Txt);
        assert!(opened.is_none());
        let opened=read(&path).unwrap();
        assert_eq!(opened.bytes.as_slice(),source);
        assert!(opened.bytes.len()>8);

        for (index,prefix) in [&b"P"[..],&b"PK"[..],&b"PK\x03"[..]].into_iter().enumerate() {
            let path=dir.0.join(format!("short-prefix-{index}.txt"));
            std::fs::write(&path,prefix).unwrap();
            let (kind,opened)=probe(&path).unwrap();
            assert_eq!(kind,pureoffice_opc::sniff(prefix,"txt"));
            assert!(opened.is_none());
            assert_eq!(read(&path).unwrap().bytes.as_slice(),prefix);
        }

        let empty=dir.0.join("empty.txt");
        std::fs::write(&empty,b"").unwrap();
        let (kind,opened)=probe(&empty).unwrap();
        assert_eq!(kind,pureoffice_opc::FileKind::Txt);
        assert!(opened.is_none());
        assert!(read(&empty).unwrap().bytes.is_empty());
    }

    #[test]
    fn nonzip_header_is_bounded_but_full_read_keeps_the_prefix_and_has_no_zip_limit() {
        let source=b"PK\x01\x02bytes beyond the header bound";
        let mut header_reader=Cursor::new(&source[4..]);
        let header=read_header(&mut header_reader,&source[..4],8).unwrap();
        assert_eq!(header.as_slice(),&source[..8]);
        assert_eq!(header_reader.position(),4);

        let mut full_reader=Cursor::new(&source[4..]);
        let full=read_all_from_prefix(&mut full_reader,&source[..4]).unwrap();
        assert_eq!(full.as_slice(),source);
        assert!(full.len()>8);
    }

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
        state.authorize_save(&copy,pureoffice_opc::FileKind::Docx).unwrap(); state.saved(ProtectionState::identify(&copy),false).unwrap();
        assert!(!state.sensitive());
        assert!(state.authorize_save(&source,pureoffice_opc::FileKind::Docx).is_err());
        state.set_password(Some("synthetic-test-password".into()));
        std::fs::write(&encrypted,b"encrypted copy").unwrap();
        state.saved(ProtectionState::identify(&encrypted),true).unwrap();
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

    #[test]
    fn read_rejects_zip_over_default_input_limit() {
        let dir=Temp::new(); std::fs::create_dir_all(&dir.0).unwrap();
        let path=dir.0.join("oversized.docx");
        let mut file=File::create(&path).unwrap();
        file.write_all(b"PK\x03\x04").unwrap();
        file.set_len(pureoffice_opc::ZipLimits::default().max_input_bytes+1).unwrap();
        drop(file);
        let Err(error)=read(&path) else { panic!("ZIP input over the default budget was accepted"); };
        let limit=pureoffice_opc::ZipLimits::default().max_input_bytes;
        assert_eq!(input_limit(&error),Some((limit,limit+1)));
    }
}
