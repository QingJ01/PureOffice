//! Password-encrypted OOXML (MS-OFFCRYPTO): the CFB container Office writes
//! instead of a zip when a document has an open password. Reads Agile
//! encryption (Office 2010+, AES with SHA-1 / SHA-256 / SHA-384 / SHA-512)
//! and Standard encryption (Office 2007, AES-ECB with SHA-1); writes Agile
//! AES-256 / SHA-512 with the `\x06DataSpaces` streams Office expects.

use aes::cipher::{BlockDecrypt, BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit, generic_array::GenericArray};
use base64::Engine;
use hmac::Mac;
use sha2::Digest;
use subtle::ConstantTimeEq;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

pub const MAX_SPIN_COUNT: u32 = 1_000_000;
pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_INFO_BYTES: usize = 64 * 1024;
const MAX_CONTAINER_BYTES: usize = 576 * 1024 * 1024;
const MAX_PACKAGE_PADDING_BYTES: u64 = MAX_PACKAGE_BYTES.div_ceil(4096) * 15;
const MAX_PACKAGE_STREAM_BYTES: u64 = 8 + MAX_PACKAGE_BYTES + MAX_PACKAGE_PADDING_BYTES;

#[derive(Debug, PartialEq)]
pub enum CryptoError {
    /// Not an encrypted OOXML container, or a damaged one.
    Corrupt(String),
    /// An encryption scheme this reader does not implement (RC4, …).
    Unsupported(String),
    WrongPassword,
    Cancelled,
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CryptoError::Corrupt(s) => write!(f, "damaged encrypted document: {s}"),
            CryptoError::Unsupported(s) => write!(f, "unsupported encryption: {s}"),
            CryptoError::WrongPassword => f.write_str("wrong password"),
            CryptoError::Cancelled => f.write_str("decryption cancelled"),
        }
    }
}

impl std::error::Error for CryptoError {}

const BLOCK_VERIFIER_INPUT: [u8; 8] = [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79];
const BLOCK_VERIFIER_VALUE: [u8; 8] = [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e];
const BLOCK_KEY: [u8; 8] = [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6];
const BLOCK_HMAC_KEY: [u8; 8] = [0x5f, 0xb2, 0xad, 0x01, 0x0c, 0xb9, 0xe1, 0xf6];
const BLOCK_HMAC_VALUE: [u8; 8] = [0xa0, 0x67, 0x7f, 0x02, 0xb2, 0x2c, 0x84, 0x33];
const SEGMENT: usize = 4096;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn parse(s: &str) -> Result<Hash, CryptoError> {
        Ok(match s {
            "SHA1" | "SHA-1" => Hash::Sha1,
            "SHA256" => Hash::Sha256,
            "SHA384" => Hash::Sha384,
            "SHA512" => Hash::Sha512,
            other => return Err(CryptoError::Unsupported(format!("hash {other}"))),
        })
    }
    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut d = D::new();
            for p in parts {
                d.update(p);
            }
            d.finalize().to_vec()
        }
        match self {
            Hash::Sha1 => run::<sha1::Sha1>(parts),
            Hash::Sha256 => run::<sha2::Sha256>(parts),
            Hash::Sha384 => run::<sha2::Sha384>(parts),
            Hash::Sha512 => run::<sha2::Sha512>(parts),
        }
    }
    fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        macro_rules! go {
            ($t:ty) => {{
                let mut m = <hmac::Hmac<$t> as Mac>::new_from_slice(key).expect("hmac takes any key");
                m.update(data);
                m.finalize().into_bytes().to_vec()
            }};
        }
        match self {
            Hash::Sha1 => go!(sha1::Sha1),
            Hash::Sha256 => go!(sha2::Sha256),
            Hash::Sha384 => go!(sha2::Sha384),
            Hash::Sha512 => go!(sha2::Sha512),
        }
    }
    fn verify_hmac(self, key: &[u8], data: &[u8], tag: &[u8]) -> Result<(), CryptoError> {
        macro_rules! check { ($t:ty) => {{ let mut m=<hmac::Hmac<$t> as Mac>::new_from_slice(key).map_err(|_|CryptoError::Corrupt("HMAC key".into()))?; m.update(data); m.verify_slice(tag).map_err(|_|CryptoError::Corrupt("Agile integrity check failed".into())) }}; }
        match self { Hash::Sha1=>check!(sha1::Sha1), Hash::Sha256=>check!(sha2::Sha256), Hash::Sha384=>check!(sha2::Sha384), Hash::Sha512=>check!(sha2::Sha512) }
    }
}

fn utf16(password: &str) -> Vec<u8> {
    password.encode_utf16().flat_map(|c| c.to_le_bytes()).collect()
}

/// `bytes` cut or padded (with `pad`) to `len`.
fn fit(mut bytes: Vec<u8>, len: usize, pad: u8) -> Vec<u8> {
    bytes.resize(len, pad);
    bytes
}

/// AES-CBC with no padding (inputs are block multiples).
fn cbc(key: &[u8], iv: &[u8], data: &[u8], encrypt: bool) -> Result<Vec<u8>, CryptoError> {
    if !data.len().is_multiple_of(16) {
        return Err(CryptoError::Corrupt("ciphertext is not whole AES blocks".into()));
    }
    let mut out=Vec::new(); out.try_reserve_exact(data.len()).map_err(|_|CryptoError::Corrupt("ciphertext allocation failed".into()))?; out.extend_from_slice(data);
    macro_rules! go {
        ($t:ty) => {{
            if encrypt {
                let mut c = cbc::Encryptor::<$t>::new_from_slices(key, iv).map_err(|_| CryptoError::Corrupt("key size".into()))?;
                for b in out.chunks_mut(16) {
                    c.encrypt_block_mut(GenericArray::from_mut_slice(b));
                }
            } else {
                let mut c = cbc::Decryptor::<$t>::new_from_slices(key, iv).map_err(|_| CryptoError::Corrupt("key size".into()))?;
                for b in out.chunks_mut(16) {
                    c.decrypt_block_mut(GenericArray::from_mut_slice(b));
                }
            }
        }};
    }
    match key.len() {
        16 => go!(aes::Aes128),
        24 => go!(aes::Aes192),
        32 => go!(aes::Aes256),
        n => return Err(CryptoError::Unsupported(format!("{}-bit key", n * 8))),
    }
    Ok(out)
}

fn ecb_decrypt(key: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if !data.len().is_multiple_of(16) { return Err(CryptoError::Corrupt("Standard ciphertext is not whole AES blocks".into())); }
    let mut out=Vec::new(); out.try_reserve_exact(data.len()).map_err(|_|CryptoError::Corrupt("ciphertext allocation failed".into()))?; out.extend_from_slice(data);
    macro_rules! go {
        ($t:ty) => {{
            let c = <$t>::new_from_slice(key).map_err(|_| CryptoError::Corrupt("key size".into()))?;
            for b in out.chunks_mut(16) {
                c.decrypt_block(GenericArray::from_mut_slice(b));
            }
        }};
    }
    match key.len() {
        16 => go!(aes::Aes128),
        24 => go!(aes::Aes192),
        32 => go!(aes::Aes256),
        n => return Err(CryptoError::Unsupported(format!("{}-bit key", n * 8))),
    }
    Ok(out)
}

fn b64(s: &str) -> Result<Vec<u8>, CryptoError> {
    base64::engine::general_purpose::STANDARD.decode(s.trim()).map_err(|_| CryptoError::Corrupt("base64".into()))
}

fn constant_time_eq(a:&[u8],b:&[u8])->bool {
    if a.len()!=b.len(){return false;}
    bool::from(a.ct_eq(b))
}

/// Strict attributes of the unique element named `local` (any prefix).
fn attrs(xml: &str, local: &str) -> Option<std::collections::HashMap<String, String>> {
    let mut r = quick_xml::Reader::from_str(xml);
    let mut found = None;
    loop {
        match r.read_event().ok()? {
            quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) if e.local_name().as_ref() == local.as_bytes() => {
                if found.is_some() { return None; }
                let mut m = std::collections::HashMap::new();
                for a in e.attributes() {
                    let a = a.ok()?;
                    let k = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
                    if m.insert(k, a.unescape_value().ok()?.into_owned()).is_some() { return None; }
                }
                found = Some(m);
            }
            quick_xml::events::Event::Eof => return found,
            _ => {}
        }
    }
}

struct Params {
    hash: Hash,
    salt: Vec<u8>,
    key_bytes: usize,
    block: usize,
    hash_size: usize,
}

fn params(m: &std::collections::HashMap<String, String>) -> Result<Params, CryptoError> {
    const ALLOWED:&[&str]=&["cipherAlgorithm","cipherChaining","hashAlgorithm","saltValue","keyBits","blockSize","hashSize","saltSize","spinCount","encryptedVerifierHashInput","encryptedVerifierHashValue","encryptedKeyValue"];
    if m.keys().any(|k|!ALLOWED.contains(&k.as_str())) { return Err(CryptoError::Unsupported("unknown encryption parameter".into())); }
    let get = |k: &str| m.get(k).ok_or_else(|| CryptoError::Corrupt(format!("missing {k}")));
    if get("cipherAlgorithm")? != "AES" {
        return Err(CryptoError::Unsupported(get("cipherAlgorithm")?.clone()));
    }
    if get("cipherChaining")? != "ChainingModeCBC" {
        return Err(CryptoError::Unsupported(get("cipherChaining")?.clone()));
    }
    let num = |k: &str| get(k).and_then(|v| v.parse::<usize>().map_err(|_| CryptoError::Corrupt(k.into())));
    let hash=Hash::parse(get("hashAlgorithm")?)?;
    let hash_size=num("hashSize")?;
    let expected=match hash { Hash::Sha1=>20, Hash::Sha256=>32, Hash::Sha384=>48, Hash::Sha512=>64 };
    let salt=b64(get("saltValue")?)?;
    let key_bits=num("keyBits")?;
    let block=num("blockSize")?;
    if !matches!(key_bits,128|192|256)||block!=16||hash_size!=expected||num("saltSize")?!=16||salt.len()!=16 { return Err(CryptoError::Corrupt("invalid encryption parameters (AES key 128/192/256, block 16, salt 16, exact hash size required)".into())); }
    Ok(Params { hash, salt, key_bytes:key_bits/8, block, hash_size })
}

/// The password hash iterated `spin` times (2.3.4.11 / 2.3.6.2).
fn spun(hash: Hash, salt: &[u8], password: &str, spin: u32) -> Vec<u8> {
    let mut h = hash.digest(&[salt, &utf16(password)]);
    for i in 0..spin {
        h = hash.digest(&[&i.to_le_bytes(), &h]);
    }
    h
}

fn spun_cancelable(hash: Hash, salt: &[u8], password: &str, spin: u32, cancelled: Option<&AtomicBool>) -> Result<Vec<u8>,CryptoError> {
    if password.len()>4096 { return Err(CryptoError::Corrupt("password exceeds 4096 UTF-8 bytes".into())); }
    let mut h=hash.digest(&[salt,&utf16(password)]);
    for i in 0..spin {
        if i%1024==0 && cancelled.is_some_and(|c|c.load(Ordering::Relaxed)) { return Err(CryptoError::Cancelled); }
        h=hash.digest(&[&i.to_le_bytes(),&h]);
    }
    Ok(h)
}

/// Decrypt an encrypted OOXML container to the plain zip package.
pub fn decrypt(container: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> { decrypt_with_cancel(container,password,None) }

pub fn decrypt_cancellable(container: &[u8], password: &str, cancelled: &AtomicBool) -> Result<Vec<u8>, CryptoError> { decrypt_with_cancel(container,password,Some(cancelled)) }

fn decrypt_with_cancel(container: &[u8], password: &str, cancelled: Option<&AtomicBool>) -> Result<Vec<u8>, CryptoError> {
    let (info,package)=load_encrypted_streams(container,cancelled)?;
    decrypt_streams(&info,&package,password,cancelled)
}

fn read_cfb_stream<R: std::io::Read>(mut stream:R,len:u64,max:u64,name:&str)->Result<Vec<u8>,CryptoError> {
    if len>max { return Err(CryptoError::Corrupt(format!("{name} exceeds {max} bytes"))); }
    let size=usize::try_from(len).map_err(|_|CryptoError::Corrupt(format!("{name} length does not fit this platform")))?;
    let mut bytes=Vec::new();
    bytes.try_reserve_exact(size).map_err(|_|CryptoError::Corrupt(format!("{name} allocation failed")))?;
    bytes.resize(size,0);
    stream.read_exact(&mut bytes).map_err(|e|CryptoError::Corrupt(format!("cannot read {name}: {e}")))?;
    let mut extra=[0u8;1];
    if stream.read(&mut extra).map_err(|e|CryptoError::Corrupt(format!("cannot validate {name}: {e}")))?!=0 {
        return Err(CryptoError::Corrupt(format!("{name} is longer than its declared stream length")));
    }
    Ok(bytes)
}

fn load_encrypted_streams(container:&[u8],cancelled:Option<&AtomicBool>)->Result<(Vec<u8>,Vec<u8>),CryptoError> {
    if cancelled.is_some_and(|c|c.load(Ordering::Relaxed)) { return Err(CryptoError::Cancelled); }
    if container.len()>MAX_CONTAINER_BYTES { return Err(CryptoError::Corrupt(format!("container exceeds {} bytes",MAX_CONTAINER_BYTES))); }
    // Read files in the wild without accepting structural damage: permissive
    // CFB parsing ignores nonessential metadata violations (stream timestamps,
    // adjacent red nodes) but still validates the tree, chains and sizes.
    let mut cfb=cfb::CompoundFile::open(std::io::Cursor::new(container)).map_err(|e|CryptoError::Corrupt(format!("invalid compound file: {e}")))?;
    if cancelled.is_some_and(|c|c.load(Ordering::Relaxed)) { return Err(CryptoError::Cancelled); }
    let info_path=std::path::Path::new("/").join("EncryptionInfo");
    let package_path=std::path::Path::new("/").join("EncryptedPackage");
    let mut info_count=0; let mut package_count=0;
    for entry in cfb.walk() {
        if entry.path()==info_path && entry.is_stream() { info_count+=1; }
        if entry.path()==package_path && entry.is_stream() { package_count+=1; }
    }
    if info_count!=1 { return Err(CryptoError::Corrupt("missing or duplicate EncryptionInfo stream".into())); }
    if package_count!=1 { return Err(CryptoError::Corrupt("missing or duplicate EncryptedPackage stream".into())); }
    let info_stream=cfb.open_stream(&info_path).map_err(|e|CryptoError::Corrupt(format!("cannot open EncryptionInfo: {e}")))?;
    let info_len=info_stream.len();
    if info_len<8 { return Err(CryptoError::Corrupt("short EncryptionInfo stream".into())); }
    let info=read_cfb_stream(info_stream,info_len,MAX_INFO_BYTES as u64,"EncryptionInfo")?;
    let package_stream=cfb.open_stream(&package_path).map_err(|e|CryptoError::Corrupt(format!("cannot open EncryptedPackage: {e}")))?;
    let package_len=package_stream.len();
    if package_len<8 { return Err(CryptoError::Corrupt("short EncryptedPackage stream".into())); }
    if package_len>MAX_PACKAGE_STREAM_BYTES { return Err(CryptoError::Corrupt(format!("EncryptedPackage exceeds {MAX_PACKAGE_STREAM_BYTES} bytes"))); }
    let package=read_cfb_stream(package_stream,package_len,MAX_PACKAGE_STREAM_BYTES,"EncryptedPackage")?;
    let declared=u64::from_le_bytes(package[..8].try_into().unwrap_or_default());
    if declared>MAX_PACKAGE_BYTES { return Err(CryptoError::Corrupt(format!("package exceeds {MAX_PACKAGE_BYTES} bytes"))); }
    Ok((info,package))
}

fn decrypt_streams(info:&[u8],package:&[u8],password:&str,cancelled:Option<&AtomicBool>)->Result<Vec<u8>,CryptoError> {
    if info.len()<8||package.len()<8 { return Err(CryptoError::Corrupt("short streams".into())); }
    if info.len()>MAX_INFO_BYTES { return Err(CryptoError::Corrupt(format!("EncryptionInfo exceeds {MAX_INFO_BYTES} bytes"))); }
    let declared=u64::from_le_bytes(package[..8].try_into().unwrap_or_default());
    if declared>MAX_PACKAGE_BYTES { return Err(CryptoError::Corrupt(format!("package exceeds {MAX_PACKAGE_BYTES} bytes"))); }
    let (major, minor) = (u16::from_le_bytes([info[0], info[1]]), u16::from_le_bytes([info[2], info[3]]));
    match (major, minor) {
        (4, 4) => agile_decrypt(&info[8..], package, password, cancelled),
        // Agile starts its XML after version + flags; Standard parsing needs
        // the flags word because its header size follows it.
        (2..=4, 2) => standard_decrypt(&info[4..], package, password, cancelled),
        _ => Err(CryptoError::Unsupported(format!("EncryptionInfo {major}.{minor}"))),
    }
}

fn agile_decrypt(xml: &[u8], package: &[u8], password: &str, cancelled: Option<&AtomicBool>) -> Result<Vec<u8>, CryptoError> {
    let xml = String::from_utf8(xml.to_vec()).map_err(|_|CryptoError::Corrupt("EncryptionInfo is not UTF-8".into()))?;
    let key_data = params(&attrs(&xml, "keyData").ok_or_else(|| CryptoError::Corrupt("no keyData".into()))?)?;
    let enc = attrs(&xml, "encryptedKey").ok_or_else(|| CryptoError::Unsupported("no password key encryptor".into()))?;
    let p = params(&enc)?;
    let spin: u32 = enc.get("spinCount").and_then(|v| v.parse().ok()).ok_or_else(|| CryptoError::Corrupt("spinCount".into()))?;
    if spin>MAX_SPIN_COUNT { return Err(CryptoError::Corrupt(format!("spinCount exceeds {MAX_SPIN_COUNT}"))); }
    let field = |k: &str| enc.get(k).ok_or_else(|| CryptoError::Corrupt(format!("missing {k}"))).and_then(|v| b64(v));
    let h = spun_cancelable(p.hash, &p.salt, password, spin, cancelled)?;
    let key_for = |block: &[u8]| fit(p.hash.digest(&[&h, block]), p.key_bytes, 0x36);
    let iv = fit(p.salt.clone(), p.block, 0x36);
    // Password check: the verifier input's hash must decrypt to the stored one.
    let input = cbc(&key_for(&BLOCK_VERIFIER_INPUT), &iv, &field("encryptedVerifierHashInput")?, false)?;
    let value = cbc(&key_for(&BLOCK_VERIFIER_VALUE), &iv, &field("encryptedVerifierHashValue")?, false)?;
    let padded_hash=p.hash_size.checked_add(15).ok_or_else(||CryptoError::Corrupt("hash field length overflow".into()))?/16*16;
    if input.len()!=16||value.len()!=padded_hash { return Err(CryptoError::Corrupt("invalid encrypted verifier field length".into())); }
    let want = p.hash.digest(&[&input[..p.salt.len().min(input.len())]]);
    if value.len() < p.hash_size || want.len() < p.hash_size || !constant_time_eq(&value[..p.hash_size],&want[..p.hash_size]) {
        return Err(CryptoError::WrongPassword);
    }
    let secret = cbc(&key_for(&BLOCK_KEY), &iv, &field("encryptedKeyValue")?, false)?;
    let padded_key=key_data.key_bytes.checked_add(15).ok_or_else(||CryptoError::Corrupt("key field length overflow".into()))?/16*16;
    if secret.len()!=padded_key { return Err(CryptoError::Corrupt("invalid encrypted key field length".into())); }
    let secret = secret[..key_data.key_bytes].to_vec();
    let di=attrs(&xml,"dataIntegrity").ok_or_else(||CryptoError::Corrupt("missing or duplicate dataIntegrity".into()))?;
    if di.keys().any(|k|!matches!(k.as_str(),"encryptedHmacKey"|"encryptedHmacValue")) { return Err(CryptoError::Unsupported("unknown dataIntegrity parameter".into())); }
    let iv_for=|block:&[u8]|fit(key_data.hash.digest(&[&key_data.salt,block]),key_data.block,0x36);
    let hmac_key=cbc(&secret,&iv_for(&BLOCK_HMAC_KEY),&b64(di.get("encryptedHmacKey").ok_or_else(||CryptoError::Corrupt("missing encryptedHmacKey".into()))?)?,false)?;
    let hmac_value=cbc(&secret,&iv_for(&BLOCK_HMAC_VALUE),&b64(di.get("encryptedHmacValue").ok_or_else(||CryptoError::Corrupt("missing encryptedHmacValue".into()))?)?,false)?;
    let padded_hmac=key_data.hash_size.checked_add(15).ok_or_else(||CryptoError::Corrupt("HMAC size overflow".into()))?/16*16;
    if hmac_key.len()!=padded_hmac||hmac_value.len()!=padded_hmac { return Err(CryptoError::Corrupt("invalid Agile HMAC field length".into())); }
    key_data.hash.verify_hmac(&hmac_key[..key_data.hash_size],package,&hmac_value[..key_data.hash_size])?;
    if cancelled.is_some_and(|c|c.load(Ordering::Relaxed)){return Err(CryptoError::Cancelled);}
    let size = usize::try_from(u64::from_le_bytes(package[..8].try_into().unwrap_or_default())).map_err(|_|CryptoError::Corrupt("package size does not fit this platform".into()))?;
    let mut remain=size; let mut expected=0usize;
    while remain>0 { let plain=remain.min(SEGMENT); let padded=plain.checked_add(15).ok_or_else(||CryptoError::Corrupt("package length overflow".into()))?/16*16; expected=expected.checked_add(padded).ok_or_else(||CryptoError::Corrupt("package length overflow".into()))?; remain-=plain; }
    if package.len().checked_sub(8)!=Some(expected) { return Err(CryptoError::Corrupt("EncryptedPackage ciphertext length does not match declared size".into())); }
    let mut out = Vec::new(); out.try_reserve_exact(expected).map_err(|_|CryptoError::Corrupt("package allocation failed".into()))?;
    for (i, seg) in package[8..].chunks(SEGMENT).enumerate() {
        if cancelled.is_some_and(|c|c.load(Ordering::Relaxed)) { return Err(CryptoError::Cancelled); }
        let iv = fit(key_data.hash.digest(&[&key_data.salt, &(i as u32).to_le_bytes()]), key_data.block, 0x36);
        let seg = &seg[..seg.len() / 16 * 16];
        out.extend(cbc(&secret, &iv, seg, false)?);
    }
    if out.len() < size {
        return Err(CryptoError::Corrupt("package shorter than its size".into()));
    }
    out.truncate(size);
    Ok(out)
}

fn standard_decrypt(info: &[u8], package: &[u8], password: &str, cancelled: Option<&AtomicBool>) -> Result<Vec<u8>, CryptoError> {
    let u32_at = |b: &[u8], o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap_or_default())).ok_or_else(|| CryptoError::Corrupt("short header".into()));
    // EncryptionInfo after the version: flags, header size, header, verifier.
    let header_size = usize::try_from(u32_at(info, 4)?).map_err(|_|CryptoError::Corrupt("header size".into()))?;
    let header_end=8usize.checked_add(header_size).filter(|e|*e<=info.len()).ok_or_else(||CryptoError::Corrupt("header length".into()))?;
    let header = info.get(8..header_end).filter(|h|h.len()>=32).ok_or_else(|| CryptoError::Corrupt("short header".into()))?;
    let alg = u32_at(header, 8)?;
    if !matches!(alg, 0x660E..=0x6610) {
        return Err(CryptoError::Unsupported(format!("algorithm {alg:#x}")));
    }
    if u32_at(header,12)?!=0x8004 { return Err(CryptoError::Unsupported("Standard encryption hash is not SHA-1".into())); }
    let key_bits=u32_at(header,16)?;
    let key_bytes = usize::try_from(key_bits/8).map_err(|_|CryptoError::Corrupt("key size".into()))?;
    if !matches!((alg,key_bits),(0x660E,128)|(0x660F,192)|(0x6610,256)) { return Err(CryptoError::Corrupt("invalid Standard AES key size".into())); }
    if cancelled.is_some_and(|c|c.load(Ordering::Relaxed)) { return Err(CryptoError::Cancelled); }
    let v = info.get(header_end..).ok_or_else(|| CryptoError::Corrupt("verifier".into()))?;
    let salt_size = usize::try_from(u32_at(v, 0)?).map_err(|_|CryptoError::Corrupt("salt size".into()))?;
    if salt_size!=16 { return Err(CryptoError::Corrupt("Standard salt size must be 16".into())); }
    let verifier_len=56usize.checked_add(salt_size).ok_or_else(||CryptoError::Corrupt("verifier length overflow".into()))?;
    if v.len()!=verifier_len { return Err(CryptoError::Corrupt("Standard verifier fields have an invalid length".into())); }
    let salt = v.get(4..4 + salt_size).ok_or_else(|| CryptoError::Corrupt("salt".into()))?;
    let verifier = v.get(4 + salt_size..20 + salt_size).ok_or_else(|| CryptoError::Corrupt("verifier".into()))?;
    let verifier_hash = v.get(24 + salt_size..56 + salt_size).ok_or_else(|| CryptoError::Corrupt("verifier hash".into()))?;
    if u32_at(v,20+salt_size)?!=20 { return Err(CryptoError::Corrupt("Standard verifier hash size must be 20".into())); }
    // 2.3.4.7: 50,000 SHA-1 spins, block 0, then the X1/X2 derivation.
    let h = spun_cancelable(Hash::Sha1, salt, password, 50_000, cancelled)?;
    let h = Hash::Sha1.digest(&[&h, &0u32.to_le_bytes()]);
    let x = |c: u8| {
        let mut buf = [c; 64];
        for (b, hb) in buf.iter_mut().zip(&h) {
            *b ^= hb;
        }
        Hash::Sha1.digest(&[&buf])
    };
    let key = [x(0x36), x(0x5c)].concat()[..key_bytes].to_vec();
    let plain = ecb_decrypt(&key, verifier)?;
    let hash = ecb_decrypt(&key, verifier_hash)?;
    if hash.len()<20 || plain.len()<16 || !constant_time_eq(&Hash::Sha1.digest(&[&plain])[..20],&hash[..20]) {
        return Err(CryptoError::WrongPassword);
    }
    let size = usize::try_from(u64::from_le_bytes(package[..8].try_into().unwrap_or_default())).map_err(|_|CryptoError::Corrupt("package size does not fit this platform".into()))?;
    if size as u64>MAX_PACKAGE_BYTES{return Err(CryptoError::Corrupt("Standard package exceeds 512 MiB".into()));}
    let expected=size.checked_add(15).ok_or_else(||CryptoError::Corrupt("Standard package size overflow".into()))?/16*16;
    // Some producers use whole-block padding and append one more AES block when
    // the plaintext is already aligned; others stop at the partially padded block.
    let expected_full_block=(size/16+1)*16;
    let actual=package.len().checked_sub(8).ok_or_else(||CryptoError::Corrupt("Standard ciphertext length does not match declared size".into()))?;
    if actual!=expected&&actual!=expected_full_block{return Err(CryptoError::Corrupt("Standard ciphertext length does not match declared size".into()));}
    let mut out = ecb_decrypt(&key, &package[8..])?;
    if out.len() < size {
        return Err(CryptoError::Corrupt("package shorter than its size".into()));
    }
    out.truncate(size);
    Ok(out)
}

fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    getrandom::getrandom(&mut v).expect("system randomness");
    v
}

/// UNICODE-LP-P4: byte length, UTF-16LE, padded to 4 bytes.
fn lp_p4(s: &str) -> Vec<u8> {
    let u = utf16(s);
    let mut v = (u.len() as u32).to_le_bytes().to_vec();
    v.extend(&u);
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
    v
}

fn version_1_0() -> [u8; 4] {
    [1, 0, 0, 0]
}

/// Encrypt the zip `package` with `password` (Agile, AES-256, SHA-512,
/// 100,000 spins) into the CFB container Office opens.
pub fn encrypt(package: &[u8], password: &str) -> Vec<u8> {
    encrypt_with(package, password, 100_000)
}

fn encrypt_with(package: &[u8], password: &str, spin: u32) -> Vec<u8> {
    let hash = Hash::Sha512;
    let (key_bytes, block, hash_size) = (32, 16, 64);
    let key_salt = random(16);
    let pw_salt = random(16);
    let secret = random(key_bytes);
    // Package: size, then each 4096-byte segment padded to a block and
    // encrypted with an IV from the key-data salt and the segment index.
    let mut enc_package = (package.len() as u64).to_le_bytes().to_vec();
    for (i, seg) in package.chunks(SEGMENT).enumerate() {
        let iv = fit(hash.digest(&[&key_salt, &(i as u32).to_le_bytes()]), block, 0x36);
        let mut seg = seg.to_vec();
        seg.resize(seg.len().div_ceil(16) * 16, 0);
        enc_package.extend(cbc(&secret, &iv, &seg, true).expect("whole blocks"));
    }
    // Integrity: HMAC of the whole EncryptedPackage stream.
    let hmac_key = random(hash_size);
    let hmac_value = hash.hmac(&hmac_key, &enc_package);
    let iv_for = |b: &[u8]| fit(hash.digest(&[&key_salt, b]), block, 0x36);
    let enc_hmac_key = cbc(&secret, &iv_for(&BLOCK_HMAC_KEY), &hmac_key, true).expect("whole blocks");
    let enc_hmac_value = cbc(&secret, &iv_for(&BLOCK_HMAC_VALUE), &hmac_value, true).expect("whole blocks");
    // Password key encryptor.
    let h = spun(hash, &pw_salt, password, spin);
    let key_for = |b: &[u8]| fit(hash.digest(&[&h, b]), key_bytes, 0x36);
    let iv = fit(pw_salt.clone(), block, 0x36);
    let verifier = random(16);
    let enc_input = cbc(&key_for(&BLOCK_VERIFIER_INPUT), &iv, &verifier, true).expect("whole blocks");
    let enc_value = cbc(&key_for(&BLOCK_VERIFIER_VALUE), &iv, &hash.digest(&[&verifier]), true).expect("whole blocks");
    let enc_key = cbc(&key_for(&BLOCK_KEY), &iv, &secret, true).expect("whole blocks");
    let e = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<encryption xmlns="http://schemas.microsoft.com/office/2006/encryption" xmlns:p="http://schemas.microsoft.com/office/2006/keyEncryptor/password" xmlns:c="http://schemas.microsoft.com/office/2006/keyEncryptor/certificate"><keyData saltSize="16" blockSize="16" keyBits="256" hashSize="64" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA512" saltValue="{}"/><dataIntegrity encryptedHmacKey="{}" encryptedHmacValue="{}"/><keyEncryptors><keyEncryptor uri="http://schemas.microsoft.com/office/2006/keyEncryptor/password"><p:encryptedKey spinCount="{spin}" saltSize="16" blockSize="16" keyBits="256" hashSize="64" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA512" saltValue="{}" encryptedVerifierHashInput="{}" encryptedVerifierHashValue="{}" encryptedKeyValue="{}"/></keyEncryptor></keyEncryptors></encryption>"#,
        e(&key_salt),
        e(&enc_hmac_key),
        e(&enc_hmac_value),
        e(&pw_salt),
        e(&enc_input),
        e(&enc_value),
        e(&enc_key)
    );
    let mut info = vec![4, 0, 4, 0, 0x40, 0, 0, 0];
    info.extend(xml.as_bytes());
    // DataSpaces: the streams that tell readers EncryptedPackage is encrypted.
    let version = {
        let mut v = lp_p4("Microsoft.Container.DataSpaces");
        for _ in 0..3 {
            v.extend(version_1_0());
        }
        v
    };
    let map = {
        let mut entry = 1u32.to_le_bytes().to_vec();
        entry.extend(0u32.to_le_bytes());
        entry.extend(lp_p4("EncryptedPackage"));
        entry.extend(lp_p4("StrongEncryptionDataSpace"));
        let mut v = 8u32.to_le_bytes().to_vec();
        v.extend(1u32.to_le_bytes());
        v.extend(((entry.len() + 4) as u32).to_le_bytes());
        v.extend(entry);
        v
    };
    let definition = {
        let mut v = 8u32.to_le_bytes().to_vec();
        v.extend(1u32.to_le_bytes());
        v.extend(lp_p4("StrongEncryptionTransform"));
        v
    };
    let primary = {
        let id = lp_p4("{FF9A3F03-56EF-4613-BDD5-5A41C1D07246}");
        let mut v = ((8 + id.len()) as u32).to_le_bytes().to_vec();
        v.extend(1u32.to_le_bytes());
        v.extend(id);
        v.extend(lp_p4("Microsoft.Container.EncryptionTransform"));
        for _ in 0..3 {
            v.extend(version_1_0());
        }
        v.extend(0u32.to_le_bytes()); // EncryptionName (empty UTF-8-LP-P4)
        v.extend(0u32.to_le_bytes()); // EncryptionBlockSize
        v.extend(0u32.to_le_bytes()); // CipherMode
        v.extend(4u32.to_le_bytes()); // Reserved
        v
    };
    let mut c = cfb::CompoundFile::create_with_version(cfb::Version::V3, std::io::Cursor::new(vec![])).expect("in-memory compound file");
    let mut put = |path: &str, data: &[u8]| {
        let mut s = c.create_stream(path).expect("new stream");
        s.write_all(data).expect("in-memory write");
    };
    put("/EncryptionInfo", &info);
    put("/EncryptedPackage", &enc_package);
    let _ = c.create_storage("/\u{6}DataSpaces");
    let _ = c.create_storage("/\u{6}DataSpaces/DataSpaceInfo");
    let _ = c.create_storage("/\u{6}DataSpaces/TransformInfo");
    let _ = c.create_storage("/\u{6}DataSpaces/TransformInfo/StrongEncryptionTransform");
    let mut put = |path: &str, data: &[u8]| {
        let mut s = c.create_stream(path).expect("new stream");
        s.write_all(data).expect("in-memory write");
    };
    put("/\u{6}DataSpaces/Version", &version);
    put("/\u{6}DataSpaces/DataSpaceMap", &map);
    put("/\u{6}DataSpaces/DataSpaceInfo/StrongEncryptionDataSpace", &definition);
    put("/\u{6}DataSpaces/TransformInfo/StrongEncryptionTransform/\u{6}Primary", &primary);
    c.flush().expect("in-memory flush");
    c.into_inner().into_inner()
}

/// Verify the integrity HMAC of an Agile container (the password is needed
/// to unwrap the HMAC key). Office checks it; tests use it to prove ours.
pub fn verify_integrity(container: &[u8], password: &str) -> Result<bool, CryptoError> {
    let (info,package)=load_encrypted_streams(container,None)?;
    if info.len()<4 { return Err(CryptoError::Corrupt("short EncryptionInfo".into())); }
    if (u16::from_le_bytes([info[0],info[1]]),u16::from_le_bytes([info[2],info[3]]))!=(4,4) {
        return Err(CryptoError::Unsupported("Standard encryption has no Agile HMAC".into()));
    }
    decrypt_streams(&info,&package,password,None).map(|_|true)
}

/// 保护工作表 / 保护工作簿 / 限制编辑 passwords (`sheetProtection`,
/// `workbookProtection`, `w:documentProtection`): base64 hash and salt of
/// SHA-512 over salt + UTF-16LE password, then `spin` rounds with the
/// iterator appended (not prepended, as encryption does).
pub fn protection_hash(password: &str, spin: u32) -> (String, String) {
    let salt = random(16);
    let e = &base64::engine::general_purpose::STANDARD;
    (e.encode(protection_spun(Hash::Sha512, &salt, password, spin)), e.encode(&salt))
}

/// Whether `password` matches a stored protection hash (`algorithm` as the
/// file names it: SHA-512, SHA-384, SHA-256 or SHA-1).
pub fn protection_verify(password: &str, algorithm: &str, hash: &str, salt: &str, spin: u32) -> bool {
    let hash_kind = match algorithm.to_ascii_uppercase().replace('-', "").as_str() { "SHA512" => Hash::Sha512, "SHA384" => Hash::Sha384, "SHA256" => Hash::Sha256, "SHA1" => Hash::Sha1, _ => return false };
    let (Ok(want), Ok(salt)) = (b64(hash), b64(salt)) else { return false };
    spin <= MAX_SPIN_COUNT && password.len() <= 4096 && constant_time_eq(&protection_spun(hash_kind, &salt, password, spin), &want)
}

fn protection_spun(hash: Hash, salt: &[u8], password: &str, spin: u32) -> Vec<u8> {
    let mut h = hash.digest(&[salt, &utf16(password)]);
    for i in 0..spin { h = hash.digest(&[&h, &i.to_le_bytes()]); }
    h
}

#[cfg(test)]
mod tests {
    #[test]
    fn protection_hashes_verify_with_iterator_after_the_hash() {
        let (hash, salt) = super::protection_hash("密码 pw", 1000);
        assert!(super::protection_verify("密码 pw", "SHA-512", &hash, &salt, 1000));
        assert!(!super::protection_verify("密码 px", "SHA-512", &hash, &salt, 1000));
        assert!(!super::protection_verify("密码 pw", "SHA-512", &hash, &salt, 999));
        assert!(!super::protection_verify("密码 pw", "MD5", &hash, &salt, 1000));
        // Iterator appended: H1 = SHA-512(H0 ‖ 0u32).
        use sha2::Digest;
        let salt_bytes = super::b64(&salt).unwrap();
        let h0 = sha2::Sha512::digest([salt_bytes.as_slice(), &super::utf16("a")].concat());
        let h1 = sha2::Sha512::digest([h0.as_slice(), &0u32.to_le_bytes()].concat());
        assert_eq!(super::protection_spun(super::Hash::Sha512, &salt_bytes, "a", 1), h1.to_vec());
    }
    use super::*;
    use std::io::{Read, Write};

    const DIR_ENTRY_COLOR: usize=67;
    const DIR_ENTRY_CREATION_TIME: usize=100;

    fn zip() -> Vec<u8> {
        // A real package, bigger than one segment so several IVs are used.
        let mut p = crate::Package::new();
        p.put("word/document.xml", "x".repeat(10_000), Some("application/xml"));
        p.write()
    }

    fn streams(container:&[u8])->(Vec<u8>,Vec<u8>) {
        let mut c=cfb::CompoundFile::open(std::io::Cursor::new(container.to_vec())).unwrap();
        let mut read=|path:&str| { let mut out=Vec::new(); c.open_stream(path).unwrap().read_to_end(&mut out).unwrap(); out };
        (read("/EncryptionInfo"),read("/EncryptedPackage"))
    }

    fn container(info:&[u8],package:&[u8])->Vec<u8> {
        let mut c=cfb::CompoundFile::create_with_version(cfb::Version::V3,std::io::Cursor::new(Vec::new())).unwrap();
        c.create_stream("/EncryptionInfo").unwrap().write_all(info).unwrap();
        c.create_stream("/EncryptedPackage").unwrap().write_all(package).unwrap();
        c.flush().unwrap(); c.into_inner().into_inner()
    }

    fn duplicate_encryption_info_container()->Vec<u8> {
        let mut c=cfb::CompoundFile::create_with_version(cfb::Version::V3,std::io::Cursor::new(Vec::new())).unwrap();
        c.create_stream("/EncryptionInfo").unwrap().write_all(&[4,4,0,0,0,0,0,0]).unwrap();
        c.create_stream("/EncryptedPackage").unwrap().write_all(&0u64.to_le_bytes()).unwrap();
        c.create_stream("/EncryptedXInfo").unwrap().write_all(&[1]).unwrap();
        c.flush().unwrap();
        let mut bytes=c.into_inner().into_inner();
        let from="EncryptedXInfo\0".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        let to="EncryptionInfo\0".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        assert_eq!(from.len(),to.len());
        let at=bytes.windows(from.len()).position(|w|w==from).unwrap();
        bytes[at..at+to.len()].copy_from_slice(&to);
        bytes
    }

    fn dir_entry_offset(bytes:&[u8],name:&str)->usize {
        let needle=format!("{name}\0").encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        bytes.windows(needle.len()).position(|w|w==needle).unwrap()
    }

    fn patch_dir_entry(bytes:&mut [u8],name:&str,offset:usize,data:&[u8]) {
        let at=dir_entry_offset(bytes,name);
        bytes[at+offset..at+offset+data.len()].copy_from_slice(data);
    }

    fn ecb_encrypt_aes128(key:&[u8;16],data:&[u8])->Vec<u8> {
        use aes::cipher::BlockEncrypt;
        assert!(data.len().is_multiple_of(16));
        let c=aes::Aes128::new_from_slice(key).unwrap();
        let mut out=data.to_vec();
        for b in out.chunks_mut(16) { c.encrypt_block(GenericArray::from_mut_slice(b)); }
        out
    }

    /// A small Standard-encryption fixture using the published msoffcrypto
    /// verifier vector for `Password1234_`; no team or user data.
    fn standard_test_container(plain:&[u8],full_block_padding:bool)->Vec<u8> {
        let key:[u8;16]=[0x40,0xb1,0x3a,0x71,0xf9,0x0b,0x96,0x6e,0x37,0x54,0x08,0xf2,0xd1,0x81,0xa1,0xaa];
        let salt=[0xe8,0x82,0x66,0x49,0x0c,0x5b,0xd1,0xee,0xbd,0x2b,0x43,0x94,0xe3,0xf8,0x30,0xef];
        let verifier=[0x51,0x6f,0x73,0x2e,0x96,0x6f,0xac,0x17,0xb1,0xc5,0xd7,0xd8,0xcc,0x36,0xc9,0x28];
        let verifier_hash=[0x2b,0x61,0x68,0xda,0xbe,0x29,0x11,0xad,0x2b,0xd3,0x7c,0x17,0x46,0x74,0x5c,0x14,0xd3,0xcf,0x1b,0xb1,0x40,0xa4,0x8f,0x4e,0x6f,0x3d,0x23,0x88,0x08,0x72,0xb1,0x6a];
        let mut padded=plain.to_vec(); padded.resize((plain.len()/16+usize::from(full_block_padding||!plain.len().is_multiple_of(16)))*16,0);
        let mut package=(plain.len() as u64).to_le_bytes().to_vec();
        package.extend(ecb_encrypt_aes128(&key,&padded));
        let mut header=Vec::new();
        for word in [0x24u32,0,0x660e,0x8004,0x80,0x18,0,0] { header.extend(word.to_le_bytes()); }
        for c in "Microsoft Enhanced RSA and AES Cryptographic Provider\0".encode_utf16() { header.extend(c.to_le_bytes()); }
        assert_eq!(header.len(),140);
        let mut info=vec![3,0,2,0];
        info.extend(0x24u32.to_le_bytes());
        info.extend((header.len() as u32).to_le_bytes());
        info.extend(header);
        info.extend(16u32.to_le_bytes());
        info.extend(salt);
        info.extend(verifier);
        info.extend(20u32.to_le_bytes());
        info.extend(verifier_hash);
        container(&info,&package)
    }

    #[test]
    fn agile_round_trip_and_wrong_password() {
        let plain = zip();
        let sealed = encrypt(&plain, "密码 pass");
        assert_eq!(crate::sniff(&sealed, "docx"), crate::FileKind::EncryptedOoxml);
        assert_eq!(decrypt(&sealed, "密码 pass").unwrap(), plain);
        assert_eq!(decrypt(&sealed, "wrong"), Err(CryptoError::WrongPassword));
        assert!(verify_integrity(&sealed, "密码 pass").unwrap(), "the HMAC Office checks is right");
        // The DataSpaces streams are there.
        let c = crate::cfb_read::Cfb::open(&sealed).unwrap();
        assert!(c.stream("EncryptionInfo").is_some() && c.stream("EncryptedPackage").is_some());
    }

    #[test]
    fn standard_decrypts_ecma376_aes_layout_and_rejects_wrong_password() {
        let plain=zip();
        let sealed=standard_test_container(&plain,false);
        assert!(cfb::CompoundFile::open_strict(std::io::Cursor::new(&sealed)).is_ok());
        assert_eq!(decrypt(&sealed,"Password1234_").unwrap(),plain.clone());
        assert_eq!(decrypt(&sealed,"Test123"),Err(CryptoError::WrongPassword));
        let mut adjacent_red=sealed.clone();
        for name in ["EncryptionInfo","EncryptedPackage"] { patch_dir_entry(&mut adjacent_red,name,DIR_ENTRY_COLOR,&[0]); }
        assert!(cfb::CompoundFile::open_strict(std::io::Cursor::new(&adjacent_red)).is_err());
        assert_eq!(decrypt(&adjacent_red,"Password1234_").unwrap(),plain);
    }

    #[test]
    fn standard_decrypts_aligned_plaintext_with_full_padding_block() {
        let plain=[7u8;32];
        let sealed=standard_test_container(&plain,true);
        assert_eq!(decrypt(&sealed,"Password1234_").unwrap(),plain.to_vec());
    }

    #[test]
    fn decrypt_accepts_wild_cfb_metadata_without_dropping_password_checks() {
        let plain=zip(); let sealed=encrypt_with(&plain,"wild",1000);
        let mut adjacent_red=sealed.clone();
        for name in ["EncryptionInfo","EncryptedPackage"] { patch_dir_entry(&mut adjacent_red,name,DIR_ENTRY_COLOR,&[0]); }
        assert!(cfb::CompoundFile::open_strict(std::io::Cursor::new(&adjacent_red)).is_err());
        assert_eq!(decrypt(&adjacent_red,"wild").unwrap(),plain);
        assert_eq!(decrypt(&adjacent_red,"wrong"),Err(CryptoError::WrongPassword));
        let mut stamped=sealed.clone();
        patch_dir_entry(&mut stamped,"EncryptedPackage",DIR_ENTRY_CREATION_TIME,&1u64.to_le_bytes());
        assert!(cfb::CompoundFile::open_strict(std::io::Cursor::new(&stamped)).is_err());
        assert_eq!(decrypt(&stamped,"wild").unwrap(),plain);
        assert_eq!(decrypt(&stamped,"wrong"),Err(CryptoError::WrongPassword));
    }

    #[test]
    fn normal_decrypt_observes_cancel_before_kdf() {
        let plain=zip(); let sealed=encrypt_with(&plain,"cancel",1000);
        let cancelled=AtomicBool::new(true);
        assert_eq!(decrypt_cancellable(&sealed,"cancel",&cancelled),Err(CryptoError::Cancelled));
    }

    #[test]
    fn normal_decrypt_rejects_tampered_agile_package_hmac() {
        let sealed=encrypt_with(&zip(),"synthetic-test-password",1000);
        let (info,mut package)=streams(&sealed); package[8]^=1;
        let damaged=container(&info,&package);
        assert!(matches!(decrypt(&damaged,"synthetic-test-password"),Err(CryptoError::Corrupt(s)) if s.contains("integrity")));
    }

    #[test]
    fn decrypt_rejects_truncated_streams_and_missing_integrity() {
        let sealed=encrypt_with(&zip(),"synthetic-test-password",1000); let (info,package)=streams(&sealed);
        assert!(decrypt(&container(&info[..7],&package),"synthetic-test-password").is_err());
        let mut truncated=package.clone(); truncated.pop();
        assert!(decrypt(&container(&info,&truncated),"synthetic-test-password").is_err());
        let xml=String::from_utf8(info[8..].to_vec()).unwrap().replace("<dataIntegrity ","<removedIntegrity ").replace("</dataIntegrity>","</removedIntegrity>");
        let mut missing=info[..8].to_vec(); missing.extend(xml.as_bytes());
        assert!(decrypt(&container(&missing,&package),"synthetic-test-password").is_err());
    }

    #[test]
    fn agile_parser_rejects_duplicate_attributes_elements_and_invalid_parameters() {
        assert!(attrs(r#"<root><keyData saltSize="16" saltSize="16"/></root>"#,"keyData").is_none());
        assert!(attrs(r#"<root><keyData/><keyData/></root>"#,"keyData").is_none());
        assert!(attrs(r#"<root><keyData saltSize="16></root>"#,"keyData").is_none());
        let mut m=std::collections::HashMap::from([
            ("cipherAlgorithm".into(),"AES".into()),("cipherChaining".into(),"ChainingModeCBC".into()),
            ("hashAlgorithm".into(),"SHA512".into()),("saltValue".into(),base64::engine::general_purpose::STANDARD.encode([1u8;16])),
            ("saltSize".into(),"16".into()),("keyBits".into(),"256".into()),("blockSize".into(),"16".into()),("hashSize".into(),"64".into())]);
        assert!(params(&m).is_ok()); m.insert("keyBits".into(),"2048".into()); assert!(params(&m).is_err());
        m.insert("keyBits".into(),"256".into()); m.insert("hashSize".into(),"32".into()); assert!(params(&m).is_err());
    }

    #[test]
    fn decrypt_rejects_over_limit_agile_spin_count_before_kdf() {
        let sealed=encrypt_with(&zip(),"spin",1000); let (mut info,package)=streams(&sealed);
        let xml=String::from_utf8(info[8..].to_vec()).unwrap().replace("spinCount=\"1000\"",&format!("spinCount=\"{}\"",MAX_SPIN_COUNT+1));
        info.truncate(8); info.extend(xml.as_bytes());
        let damaged=container(&info,&package);
        assert!(matches!(decrypt(&damaged,"spin"),Err(CryptoError::Corrupt(s)) if s.contains("spinCount exceeds")));
    }

    #[test]
    fn decrypt_bounds_encryption_info_and_standard_has_no_agile_hmac_claim() {
        let info=vec![0;MAX_INFO_BYTES+1]; let package=0u64.to_le_bytes();
        assert!(matches!(decrypt(&container(&info,&package),"pw"),Err(CryptoError::Corrupt(s)) if s.contains("EncryptionInfo exceeds")));
        let standard=container(&[2,0,2,0,0,0,0,0],&package);
        assert!(matches!(verify_integrity(&standard,"pw"),Err(CryptoError::Unsupported(s)) if s.contains("no Agile HMAC")));
    }

    #[test]
    fn cfb_loader_rejects_malformed_and_duplicate_critical_streams() {
        assert!(decrypt(b"\xD0\xCF\x11\xE0", "pw").is_err());
        let duplicate=duplicate_encryption_info_container();
        assert!(decrypt(&duplicate,"pw").is_err());
        assert!(verify_integrity(&duplicate,"pw").is_err());
    }

    #[test]
    fn declared_package_limit_is_checked_before_decryption() {
        let package=(MAX_PACKAGE_BYTES+1).to_le_bytes();
        let bad=container(&[4,0,4,0,0,0,0,0],&package);
        assert!(matches!(decrypt(&bad,"anything"),Err(CryptoError::Corrupt(s)) if s.contains("exceeds")));
    }

    #[test]
    fn hmac_verification_uses_standard_known_vectors() {
        let key=b"key"; let data=b"The quick brown fox jumps over the lazy dog";
        let cases=[(Hash::Sha1,"de7c9b85b8b78aa6bc8a7a36f70a90701c9db4d9"),(Hash::Sha256,"f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"),(Hash::Sha384,"d7f4727e2c0b39ae0f1e40cc96f60242d5b7801841cea6fc592c5d3e1ae50700582a96cf35e1e554995fe4e03381c237"),(Hash::Sha512,"b42af09057bac1e2d41708e48a902e09b5ff7f12ab428a4fe86653c73dd248fb82f948a549f7b791a5b41915ee4d1ec3935357e4e2317250d0372afa2ebeeb3a")];
        for (hash,hex) in cases { let bytes=(0..hex.len()).step_by(2).map(|i|u8::from_str_radix(&hex[i..i+2],16).unwrap()).collect::<Vec<_>>(); assert!(hash.verify_hmac(key,data,&bytes).is_ok()); }
    }
}
