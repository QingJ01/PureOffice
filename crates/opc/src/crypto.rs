//! Password-encrypted OOXML (MS-OFFCRYPTO): the CFB container Office writes
//! instead of a zip when a document has an open password. Reads Agile
//! encryption (Office 2010+, AES with SHA-1 / SHA-256 / SHA-384 / SHA-512)
//! and Standard encryption (Office 2007, AES-ECB with SHA-1); writes Agile
//! AES-256 / SHA-512 with the `\x06DataSpaces` streams Office expects.

use aes::cipher::{BlockDecrypt, BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit, generic_array::GenericArray};
use base64::Engine;
use hmac::Mac;
use sha2::Digest;
use std::io::{Read, Write};

#[derive(Debug, PartialEq)]
pub enum CryptoError {
    /// Not an encrypted OOXML container, or a damaged one.
    Corrupt(String),
    /// An encryption scheme this reader does not implement (RC4, …).
    Unsupported(String),
    WrongPassword,
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CryptoError::Corrupt(s) => write!(f, "damaged encrypted document: {s}"),
            CryptoError::Unsupported(s) => write!(f, "unsupported encryption: {s}"),
            CryptoError::WrongPassword => f.write_str("wrong password"),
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
    let mut out = data.to_vec();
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
    let mut out = data[..data.len() / 16 * 16].to_vec();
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

/// Attributes of the first element named `local` (any prefix) in `xml`.
fn attrs(xml: &str, local: &str) -> Option<std::collections::HashMap<String, String>> {
    let mut r = quick_xml::Reader::from_str(xml);
    loop {
        match r.read_event().ok()? {
            quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) if e.local_name().as_ref() == local.as_bytes() => {
                let mut m = std::collections::HashMap::new();
                for a in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
                    m.insert(k, a.unescape_value().ok()?.into_owned());
                }
                return Some(m);
            }
            quick_xml::events::Event::Eof => return None,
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
    let get = |k: &str| m.get(k).ok_or_else(|| CryptoError::Corrupt(format!("missing {k}")));
    if get("cipherAlgorithm")? != "AES" {
        return Err(CryptoError::Unsupported(get("cipherAlgorithm")?.clone()));
    }
    if get("cipherChaining")? != "ChainingModeCBC" {
        return Err(CryptoError::Unsupported(get("cipherChaining")?.clone()));
    }
    let num = |k: &str| get(k).and_then(|v| v.parse::<usize>().map_err(|_| CryptoError::Corrupt(k.into())));
    Ok(Params { hash: Hash::parse(get("hashAlgorithm")?)?, salt: b64(get("saltValue")?)?, key_bytes: num("keyBits")? / 8, block: num("blockSize")?, hash_size: num("hashSize")? })
}

/// The password hash iterated `spin` times (2.3.4.11 / 2.3.6.2).
fn spun(hash: Hash, salt: &[u8], password: &str, spin: u32) -> Vec<u8> {
    let mut h = hash.digest(&[salt, &utf16(password)]);
    for i in 0..spin {
        h = hash.digest(&[&i.to_le_bytes(), &h]);
    }
    h
}

/// Decrypt an encrypted OOXML container to the plain zip package.
pub fn decrypt(container: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    let cfb = crate::cfb_read::Cfb::open(container).ok_or_else(|| CryptoError::Corrupt("not a compound file".into()))?;
    let info = cfb.stream("EncryptionInfo").ok_or_else(|| CryptoError::Corrupt("no EncryptionInfo".into()))?;
    let package = cfb.stream("EncryptedPackage").ok_or_else(|| CryptoError::Corrupt("no EncryptedPackage".into()))?;
    if info.len() < 8 || package.len() < 8 {
        return Err(CryptoError::Corrupt("short streams".into()));
    }
    let (major, minor) = (u16::from_le_bytes([info[0], info[1]]), u16::from_le_bytes([info[2], info[3]]));
    match (major, minor) {
        (4, 4) => agile_decrypt(&info[8..], &package, password),
        (2..=4, 2) => standard_decrypt(&info[8..], &package, password),
        _ => Err(CryptoError::Unsupported(format!("EncryptionInfo {major}.{minor}"))),
    }
}

fn agile_decrypt(xml: &[u8], package: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    let xml = String::from_utf8_lossy(xml);
    let key_data = params(&attrs(&xml, "keyData").ok_or_else(|| CryptoError::Corrupt("no keyData".into()))?)?;
    let enc = attrs(&xml, "encryptedKey").ok_or_else(|| CryptoError::Unsupported("no password key encryptor".into()))?;
    let p = params(&enc)?;
    let spin: u32 = enc.get("spinCount").and_then(|v| v.parse().ok()).ok_or_else(|| CryptoError::Corrupt("spinCount".into()))?;
    let field = |k: &str| enc.get(k).ok_or_else(|| CryptoError::Corrupt(format!("missing {k}"))).and_then(|v| b64(v));
    let h = spun(p.hash, &p.salt, password, spin);
    let key_for = |block: &[u8]| fit(p.hash.digest(&[&h, block]), p.key_bytes, 0x36);
    let iv = fit(p.salt.clone(), p.block, 0x36);
    // Password check: the verifier input's hash must decrypt to the stored one.
    let input = cbc(&key_for(&BLOCK_VERIFIER_INPUT), &iv, &field("encryptedVerifierHashInput")?, false)?;
    let value = cbc(&key_for(&BLOCK_VERIFIER_VALUE), &iv, &field("encryptedVerifierHashValue")?, false)?;
    let want = p.hash.digest(&[&input[..p.salt.len().min(input.len())]]);
    if value.len() < p.hash_size || want.len() < p.hash_size || value[..p.hash_size] != want[..p.hash_size] {
        return Err(CryptoError::WrongPassword);
    }
    let secret = cbc(&key_for(&BLOCK_KEY), &iv, &field("encryptedKeyValue")?, false)?;
    let secret = fit(secret, key_data.key_bytes, 0);
    let size = u64::from_le_bytes(package[..8].try_into().unwrap_or_default()) as usize;
    let mut out = Vec::with_capacity(size);
    for (i, seg) in package[8..].chunks(SEGMENT).enumerate() {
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

fn standard_decrypt(info: &[u8], package: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    let u32_at = |b: &[u8], o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap_or_default())).ok_or_else(|| CryptoError::Corrupt("short header".into()));
    // EncryptionInfo after the version: flags, header size, header, verifier.
    let header_size = u32_at(info, 4)? as usize;
    let header = info.get(8..8 + header_size).ok_or_else(|| CryptoError::Corrupt("header".into()))?;
    let alg = u32_at(header, 8)?;
    if !matches!(alg, 0x660E..=0x6610) {
        return Err(CryptoError::Unsupported(format!("algorithm {alg:#x}")));
    }
    let key_bytes = u32_at(header, 16)? as usize / 8;
    let v = info.get(8 + header_size..).ok_or_else(|| CryptoError::Corrupt("verifier".into()))?;
    let salt_size = u32_at(v, 0)? as usize;
    let salt = v.get(4..4 + salt_size).ok_or_else(|| CryptoError::Corrupt("salt".into()))?;
    let verifier = v.get(4 + salt_size..20 + salt_size).ok_or_else(|| CryptoError::Corrupt("verifier".into()))?;
    let verifier_hash = v.get(24 + salt_size..56 + salt_size).ok_or_else(|| CryptoError::Corrupt("verifier hash".into()))?;
    // 2.3.4.7: 50,000 SHA-1 spins, block 0, then the X1/X2 derivation.
    let h = spun(Hash::Sha1, salt, password, 50_000);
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
    if Hash::Sha1.digest(&[&plain])[..20] != hash[..20] {
        return Err(CryptoError::WrongPassword);
    }
    let size = u64::from_le_bytes(package[..8].try_into().unwrap_or_default()) as usize;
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
    let mut cfb = cfb::CompoundFile::open(std::io::Cursor::new(container)).map_err(|e| CryptoError::Corrupt(e.to_string()))?;
    let mut read = |p: &str| -> Result<Vec<u8>, CryptoError> {
        let mut v = vec![];
        cfb.open_stream(p).map_err(|e| CryptoError::Corrupt(e.to_string()))?.read_to_end(&mut v).map_err(|e| CryptoError::Corrupt(e.to_string()))?;
        Ok(v)
    };
    let info = read("/EncryptionInfo")?;
    let package = read("/EncryptedPackage")?;
    let xml = String::from_utf8_lossy(&info[8..]).into_owned();
    let kd = params(&attrs(&xml, "keyData").ok_or_else(|| CryptoError::Corrupt("keyData".into()))?)?;
    let di = attrs(&xml, "dataIntegrity").ok_or_else(|| CryptoError::Corrupt("dataIntegrity".into()))?;
    let enc = attrs(&xml, "encryptedKey").ok_or_else(|| CryptoError::Corrupt("encryptedKey".into()))?;
    let p = params(&enc)?;
    let spin: u32 = enc.get("spinCount").and_then(|v| v.parse().ok()).unwrap_or(100_000);
    let h = spun(p.hash, &p.salt, password, spin);
    let key = fit(p.hash.digest(&[&h, &BLOCK_KEY]), p.key_bytes, 0x36);
    let secret = fit(cbc(&key, &fit(p.salt.clone(), p.block, 0x36), &b64(&enc["encryptedKeyValue"])?, false)?, kd.key_bytes, 0);
    let iv_for = |b: &[u8]| fit(kd.hash.digest(&[&kd.salt, b]), kd.block, 0x36);
    let hmac_key = cbc(&secret, &iv_for(&BLOCK_HMAC_KEY), &b64(&di["encryptedHmacKey"])?, false)?;
    let hmac_value = cbc(&secret, &iv_for(&BLOCK_HMAC_VALUE), &b64(&di["encryptedHmacValue"])?, false)?;
    let want = kd.hash.hmac(&hmac_key[..kd.hash_size], &package);
    Ok(hmac_value[..kd.hash_size] == want[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip() -> Vec<u8> {
        // A real package, bigger than one segment so several IVs are used.
        let mut p = crate::Package::new();
        p.put("word/document.xml", "x".repeat(10_000), Some("application/xml"));
        p.write()
    }

    #[test]
    fn agile_round_trip_and_wrong_password() {
        let plain = zip();
        let sealed = encrypt_with(&plain, "密码 pass", 1000);
        assert_eq!(crate::sniff(&sealed, "docx"), crate::FileKind::EncryptedOoxml);
        assert_eq!(decrypt(&sealed, "密码 pass").unwrap(), plain);
        assert_eq!(decrypt(&sealed, "wrong"), Err(CryptoError::WrongPassword));
        assert!(verify_integrity(&sealed, "密码 pass").unwrap(), "the HMAC Office checks is right");
        // The DataSpaces streams are there.
        let c = crate::cfb_read::Cfb::open(&sealed).unwrap();
        assert!(c.stream("EncryptionInfo").is_some() && c.stream("EncryptedPackage").is_some());
    }
}
