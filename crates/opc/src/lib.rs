//! Open Packaging Conventions: the zip + `[Content_Types].xml` + `_rels`
//! container shared by .docx / .xlsx / .pptx (ECMA-376 Part 2), plus
//! [`sniff`], which tells every file kind PureOffice opens apart by its bytes.
//!
//! [`Package`] keeps every part it read, byte for byte and in archive order,
//! so an engine that only understands some parts can write the rest back
//! untouched ([`Package::write`]).

pub mod crypto;
pub mod cfb_read;
pub mod chart;
pub mod compatibility;
pub mod xml;
mod sniff;
pub use sniff::{FileKind, Family, is_zip_prefix, sniff};
mod validated_zip;
pub use validated_zip::{LimitKind, ValidatedZip, ZipLimits};

use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::Arc;

pub const REL_OFFICE_DOCUMENT: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
pub const REL_CORE_PROPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
pub const REL_EXT_PROPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties";
/// Prefix of every officeDocument relationship type (`{REL}/image`, …).
pub const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

#[derive(Debug)]
pub enum Error {
    /// Not a zip archive at all.
    NotZip,
    /// A ZIP input or expansion budget was exceeded.
    Limit { kind: LimitKind, limit: u64, actual: u64 },
    /// A part could not be read (name).
    Part(String),
    Xml(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotZip => write!(f, "not a zip archive"),
            Error::Limit { kind, limit, actual } => write!(f, "{kind:?} limit exceeded: {actual} > {limit}"),
            Error::Part(p) => write!(f, "unreadable part {p}"),
            Error::Xml(e) => write!(f, "malformed XML: {e}"),
        }
    }
}

impl std::error::Error for Error {}

fn read_part_bounded(
    file: &mut impl Read,
    name: &str,
    declared: u64,
    limits: ZipLimits,
    total: &mut u64,
    collect: bool,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let mut actual = 0u64;
    let mut buffer = [0u8; 8192];
    loop {
        let remaining = limits
            .max_part_bytes
            .saturating_sub(actual)
            .min(limits.max_total_expanded_bytes.saturating_sub(*total))
            .min(declared.saturating_sub(actual));
        let read_len = remaining.saturating_add(1).min(buffer.len() as u64).max(1) as usize;
        let read = file.read(&mut buffer[..read_len]).map_err(|_| Error::Part(name.into()))?;
        if read == 0 {
            break;
        }
        let next_actual = actual.saturating_add(read as u64);
        check_read_limit(LimitKind::PartBytes, limits.max_part_bytes, next_actual)?;
        let next_total = total.saturating_add(read as u64);
        check_read_limit(LimitKind::TotalExpandedBytes, limits.max_total_expanded_bytes, next_total)?;
        if next_actual > declared {
            return Err(Error::Part(name.into()));
        }
        if collect {
            if bytes.capacity().saturating_sub(bytes.len()) < read {
                let allowed = limits
                    .max_part_bytes
                    .saturating_sub(actual)
                    .min(limits.max_total_expanded_bytes.saturating_sub(*total))
                    .min(declared.saturating_sub(actual));
                let growth = bytes.len().max(64 * 1024) as u64;
                let reserve = usize::try_from(allowed.min(growth))
                    .map_err(|_| Error::Part(name.into()))?
                    .max(read);
                bytes.try_reserve_exact(reserve).map_err(|_| Error::Part(name.into()))?;
            }
            bytes.extend_from_slice(&buffer[..read]);
        }
        actual = next_actual;
        *total = next_total;
    }
    if actual != declared {
        return Err(Error::Part(name.into()));
    }
    Ok(bytes)
}

fn check_read_limit(kind: LimitKind, limit: u64, actual: u64) -> Result<(), Error> {
    if actual > limit {
        Err(Error::Limit { kind, limit, actual })
    } else {
        Ok(())
    }
}

/// One `<Relationship>`. `target` is resolved to a part name (no leading
/// `/`) unless `external`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rel {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub external: bool,
}

impl Rel {
    /// The relationship type's last segment (`image`, `slide`, `worksheet`).
    pub fn short_kind(&self) -> &str {
        self.kind.rsplit('/').next().unwrap_or(&self.kind)
    }
}

/// `[Content_Types].xml`: extension defaults and per-part overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentTypes {
    pub defaults: BTreeMap<String, String>,
    pub overrides: BTreeMap<String, String>,
}

impl ContentTypes {
    pub fn of(&self, part: &str) -> Option<&str> {
        let p = part.trim_start_matches('/');
        self.overrides.get(p).or_else(|| p.rsplit_once('.').and_then(|(_, e)| self.defaults.get(&e.to_ascii_lowercase()))).map(|s| s.as_str())
    }

    pub fn parse(xml: &str) -> Result<ContentTypes, Error> {
        let mut ct = ContentTypes::default();
        for (name, attrs) in elements(xml)? {
            let get = |k: &str| attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
            match name.as_str() {
                "Default" => if let (Some(e), Some(t)) = (get("Extension"), get("ContentType")) { ct.defaults.insert(e.to_ascii_lowercase(), t); },
                "Override" => if let (Some(p), Some(t)) = (get("PartName"), get("ContentType")) { ct.overrides.insert(p.trim_start_matches('/').to_string(), t); },
                _ => {}
            }
        }
        Ok(ct)
    }

    pub fn to_xml(&self) -> String {
        let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#);
        s.push_str("\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">");
        for (e, t) in &self.defaults {
            s.push_str(&format!(r#"<Default Extension="{}" ContentType="{}"/>"#, esc(e), esc(t)));
        }
        for (p, t) in &self.overrides {
            s.push_str(&format!(r#"<Override PartName="/{}" ContentType="{}"/>"#, esc(p), esc(t)));
        }
        s.push_str("</Types>");
        s
    }
}

type ZipArchive = zip::ZipArchive<std::io::Cursor<Vec<u8>>>;

/// Below this size compressing a part takes about as long as starting a thread.
const LARGE_PART: usize = 128 * 1024;

fn put(z: &mut zip::ZipWriter<std::io::Cursor<Vec<u8>>>, name: &str, data: &[u8]) {
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o644);
    if z.start_file(name, o).is_ok() { let _ = z.write_all(data); }
}

/// A package in memory: every part's bytes in archive order, and the
/// parsed content types. Rels parts stay ordinary parts; [`Package::rels`]
/// parses them on demand. Copies of a package share the bytes.
#[derive(Clone, Debug, Default)]
pub struct Package {
    pub parts: Vec<(String, Arc<Vec<u8>>)>,
    pub content_types: ContentTypes,
}

impl Package {
    pub fn has_macros(&self) -> bool {
        let main=self.main_part();
        main.as_ref().and_then(|p|self.content_type(p)).is_some_and(|ct|ct.to_ascii_lowercase().contains("macroenabled"))
            || self.parts.iter().any(|(p,_)|p.to_ascii_lowercase().contains("vbaproject") || self.content_type(p).is_some_and(|ct|ct.to_ascii_lowercase().contains("vbaproject")))
            || main.as_ref().is_some_and(|p|self.rels(p).iter().any(|r|r.short_kind().eq_ignore_ascii_case("vbaProject")))
    }

    pub fn new() -> Package {
        let mut p = Package::default();
        p.content_types.defaults.insert("rels".into(), "application/vnd.openxmlformats-package.relationships+xml".into());
        p.content_types.defaults.insert("xml".into(), "application/xml".into());
        p
    }

    pub fn read(bytes: &[u8]) -> Result<Package, Error> {
        let validated = ValidatedZip::new(bytes)?;
        Self::read_validated(&validated)
    }

    /// Read every part of a structurally validated ZIP, enforcing actual byte budgets and CRCs.
    pub fn read_validated(validated: &ValidatedZip<'_>) -> Result<Package, Error> {
        let mut z = validated.archive()?;
        if z.len() != validated.entries.len() {
            return Err(Error::NotZip);
        }
        let mut parts = Vec::new();
        parts.try_reserve_exact(z.len()).map_err(|_| Error::NotZip)?;
        let mut ct = None;
        let limits = validated.limits();
        let mut total = 0u64;
        for i in 0..z.len() {
            let mut f = z.by_index(i).map_err(|_| Error::Part(format!("#{i}")))?;
            let expected = &validated.entries[i];
            let method = match expected.method {
                0 => zip::CompressionMethod::Stored,
                8 => zip::CompressionMethod::Deflated,
                _ => return Err(Error::NotZip),
            };
            if f.name_raw() != expected.name.as_bytes()
                || f.size() != expected.uncompressed_size
                || f.compressed_size() != expected.compressed_size
                || f.crc32() != expected.crc32
                || f.compression() != method
                || f.is_dir() != expected.is_dir
            {
                return Err(Error::NotZip);
            }
            let name = expected.name.clone();
            let collect = !expected.is_dir;
            let b = read_part_bounded(
                &mut f,
                &name,
                expected.uncompressed_size,
                limits,
                &mut total,
                collect,
            )?;
            if !collect {
                continue;
            }
            if name == "[Content_Types].xml" {
                ct = Some(ContentTypes::parse(&String::from_utf8_lossy(&b))?);
            } else {
                parts.push((name, Arc::new(b)));
            }
        }
        // Hand-built and older producer zips sometimes omit the content
        // types; the parts are still usable, so read them with the defaults.
        Ok(Package { parts, content_types: ct.unwrap_or_else(|| Package::new().content_types) })
    }

    /// The zip, content types first (the order Office writes and some
    /// readers expect), then every part in its current order.
    pub fn write(&self) -> Vec<u8> { self.write_on(std::thread::available_parallelism().map_or(1, usize::from)) }

    fn write_on(&self, threads: usize) -> Vec<u8> {
        let mut packed = self.pack_large(threads);
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        put(&mut z, "[Content_Types].xml", self.content_types.to_xml().as_bytes());
        for (i, (n, b)) in self.parts.iter().enumerate() {
            let copied = packed.get_mut(i).and_then(Option::take).is_some_and(|mut a| a.by_index_raw(0).is_ok_and(|f| z.raw_copy_file(f).is_ok()));
            if !copied { put(&mut z, n, b); }
        }
        z.finish().map(|c| c.into_inner()).unwrap_or_default()
    }

    /// The large parts compressed several at a time, each into an archive of
    /// its own to copy its entry from. None where there is nothing to gain
    /// (and all of them left out when that is everywhere).
    fn pack_large(&self, threads: usize) -> Vec<Option<ZipArchive>> {
        let mut large: Vec<usize> = (0..self.parts.len()).filter(|&i| self.parts[i].1.len() >= LARGE_PART).collect();
        let threads = threads.min(large.len());
        if threads < 2 { return vec![] }
        // The largest first, so that none of them is left for the end.
        large.sort_by_key(|&i| std::cmp::Reverse(self.parts[i].1.len()));
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut done = vec![];
            while let Some(&i) = large.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
                put(&mut z, &self.parts[i].0, &self.parts[i].1);
                if let Ok(a) = z.finish() && let Ok(a) = zip::ZipArchive::new(a) && a.len() == 1 { done.push((i, a)); }
            }
            done
        };
        let mut out: Vec<Option<ZipArchive>> = self.parts.iter().map(|_| None).collect();
        std::thread::scope(|s| {
            // A thread that cannot be had is done without.
            let started: Vec<_> = (0..threads).filter_map(|_| std::thread::Builder::new().spawn_scoped(s, work).ok()).collect();
            for (i, a) in started.into_iter().filter_map(|t| t.join().ok()).flatten() { out[i] = Some(a); }
        });
        out
    }

    /// Serialize and validate the ZIP structure and default declared-byte budgets.
    ///
    /// This does not decompress parts, verify their stored CRCs by reading, or validate XML or
    /// document semantics. Use [`Package::read`] or [`Package::read_validated`] for bounded part
    /// reads and actual size/CRC verification.
    pub fn write_checked(&self) -> Result<Vec<u8>, Error> {
        self.write_checked_with_limits(ZipLimits::default())
    }

    fn write_checked_with_limits(&self, limits: ZipLimits) -> Result<Vec<u8>, Error> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let put = |z: &mut zip::ZipWriter<std::io::Cursor<Vec<u8>>>, name: &str, data: &[u8]| -> Result<(), Error> {
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o644);
            z.start_file(name, options).map_err(|_| Error::Part(name.into()))?;
            z.write_all(data).map_err(|_| Error::Part(name.into()))
        };
        put(&mut z, "[Content_Types].xml", self.content_types.to_xml().as_bytes())?;
        for (name, data) in &self.parts {
            put(&mut z, name, data)?;
        }
        let bytes = z.finish().map_err(|_| Error::NotZip)?.into_inner();
        if limits == ZipLimits::default() {
            let _ = ValidatedZip::new(&bytes)?;
        } else {
            let _ = ValidatedZip::with_limits(&bytes, limits)?;
        }
        Ok(bytes)
    }

    pub fn get(&self, part: &str) -> Option<&[u8]> {
        let p = part.trim_start_matches('/');
        self.parts.iter().find(|(n, _)| n == p).map(|(_, b)| b.as_slice())
    }

    pub fn text(&self, part: &str) -> Option<String> {
        self.get(part).map(|b| String::from_utf8_lossy(strip_bom(b)).into_owned())
    }

    pub fn has(&self, part: &str) -> bool {
        self.get(part).is_some()
    }

    /// Replace or append a part; `content_type` adds an override (None keeps
    /// whatever the extension default says).
    pub fn put(&mut self, part: &str, bytes: impl Into<Vec<u8>>, content_type: Option<&str>) {
        let p = part.trim_start_matches('/').to_string();
        if let Some(t) = content_type {
            self.content_types.overrides.insert(p.clone(), t.to_string());
        }
        let bytes = Arc::new(bytes.into());
        match self.parts.iter_mut().find(|(n, _)| *n == p) {
            Some(slot) => slot.1 = bytes,
            None => self.parts.push((p, bytes)),
        }
    }

    pub fn remove(&mut self, part: &str) -> Option<Vec<u8>> {
        let p = part.trim_start_matches('/');
        self.content_types.overrides.remove(p);
        let i = self.parts.iter().position(|(n, _)| n == p)?;
        Some(Arc::unwrap_or_clone(self.parts.remove(i).1))
    }

    /// Make sure an extension has a default content type (media parts).
    pub fn default_type(&mut self, ext: &str, content_type: &str) {
        self.content_types.defaults.entry(ext.to_ascii_lowercase()).or_insert_with(|| content_type.to_string());
    }

    pub fn content_type(&self, part: &str) -> Option<&str> {
        self.content_types.of(part)
    }

    /// Relationships whose source is `part` (`""` for the package root).
    pub fn rels(&self, part: &str) -> Vec<Rel> {
        let name = rels_name(part);
        self.text(&name).and_then(|x| parse_rels(&x, part).ok()).unwrap_or_default()
    }

    pub fn set_rels(&mut self, part: &str, rels: &[Rel]) {
        let name = rels_name(part);
        if rels.is_empty() {
            self.remove(&name);
        } else {
            self.put(&name, rels_xml(rels, part), None);
        }
    }

    /// The main part (`word/document.xml`, `xl/workbook.xml`,
    /// `ppt/presentation.xml`) per the root officeDocument relationship.
    pub fn main_part(&self) -> Option<String> {
        self.rels("").into_iter().find(|r| r.kind == REL_OFFICE_DOCUMENT || r.kind.ends_with("/officeDocument")).map(|r| r.target)
    }

    /// The part `rel_id` of `part` points at.
    pub fn target(&self, part: &str, rel_id: &str) -> Option<Rel> {
        self.rels(part).into_iter().find(|r| r.id == rel_id)
    }

    /// A part name under `dir` not taken yet: `dir/{stem}{n}.{ext}`, n ≥ 1.
    pub fn free_name(&self, dir: &str, stem: &str, ext: &str) -> String {
        (1..).map(|n| format!("{}/{stem}{n}.{ext}", dir.trim_end_matches('/'))).find(|c| !self.has(c)).unwrap()
    }
}

/// `word/document.xml` → `word/_rels/document.xml.rels`; `""` → `_rels/.rels`.
pub fn rels_name(part: &str) -> String {
    let p = part.trim_start_matches('/');
    match p.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None if p.is_empty() => "_rels/.rels".into(),
        None => format!("_rels/{p}.rels"),
    }
}

/// Resolve a relationship target against its source part's directory.
pub fn resolve(source: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return normalize(abs);
    }
    let base = source.trim_start_matches('/').rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    normalize(&if base.is_empty() { target.to_string() } else { format!("{base}/{target}") })
}

/// The inverse of [`resolve`]: how `source` should spell `part` in its rels.
pub fn relative(source: &str, part: &str) -> String {
    let from: Vec<&str> = source.trim_start_matches('/').rsplit_once('/').map(|(d, _)| d.split('/').collect()).unwrap_or_default();
    let to: Vec<&str> = part.trim_start_matches('/').split('/').collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = vec![".."; from.len() - common];
    out.extend(&to[common..]);
    out.join("/")
}

fn normalize(p: &str) -> String {
    let mut out: Vec<&str> = vec![];
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => { out.pop(); }
            s => out.push(s),
        }
    }
    out.join("/")
}

pub fn parse_rels(xml: &str, source: &str) -> Result<Vec<Rel>, Error> {
    let mut v = vec![];
    for (name, attrs) in elements(xml)? {
        if name != "Relationship" {
            continue;
        }
        let get = |k: &str| attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let external = get("TargetMode") == "External";
        let raw = get("Target");
        v.push(Rel { id: get("Id"), kind: get("Type"), target: if external { raw } else { resolve(source, &raw) }, external });
    }
    Ok(v)
}

pub fn rels_xml(rels: &[Rel], source: &str) -> String {
    let mut s = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#);
    s.push_str("\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    for r in rels {
        let t = if r.external { r.target.clone() } else { relative(source, &r.target) };
        s.push_str(&format!(r#"<Relationship Id="{}" Type="{}" Target="{}"{}/>"#, esc(&r.id), esc(&r.kind), esc(&t), if r.external { r#" TargetMode="External""# } else { "" }));
    }
    s.push_str("</Relationships>");
    s
}

/// The next free `rIdN` in `rels`.
pub fn next_rel_id(rels: &[Rel]) -> String {
    let max = rels.iter().filter_map(|r| r.id.strip_prefix("rId").and_then(|n| n.parse::<u32>().ok())).max().unwrap_or(0);
    format!("rId{}", max + 1)
}

/// Flat (local name, attributes) list of every start/empty element.
fn elements(xml: &str) -> Result<Vec<(String, Vec<(String, String)>)>, Error> {
    let mut r = Reader::from_str(xml);
    let mut out = vec![];
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                let attrs = e.attributes().flatten().map(|a| (String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(), a.unescape_value().map(|v| v.into_owned()).unwrap_or_default())).collect();
                out.push((name, attrs));
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(Error::Xml(e.to_string())),
            _ => {}
        }
    }
    Ok(out)
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c => o.push(c),
        }
    }
    o
}

fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rels_names_and_paths() {
        assert_eq!(rels_name(""), "_rels/.rels");
        assert_eq!(rels_name("word/document.xml"), "word/_rels/document.xml.rels");
        assert_eq!(resolve("word/document.xml", "media/a.png"), "word/media/a.png");
        assert_eq!(resolve("ppt/slides/slide1.xml", "../slideLayouts/slideLayout2.xml"), "ppt/slideLayouts/slideLayout2.xml");
        assert_eq!(resolve("", "word/document.xml"), "word/document.xml");
        assert_eq!(resolve("xl/workbook.xml", "/xl/worksheets/sheet1.xml"), "xl/worksheets/sheet1.xml");
        assert_eq!(relative("ppt/slides/slide1.xml", "ppt/slideLayouts/slideLayout2.xml"), "../slideLayouts/slideLayout2.xml");
        assert_eq!(relative("word/document.xml", "word/media/a.png"), "media/a.png");
        assert_eq!(relative("", "word/document.xml"), "word/document.xml");
    }

    #[test]
    fn package_round_trip_keeps_unknown_parts() {
        let mut p = Package::new();
        p.put("word/document.xml", "<w:document/>", Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"));
        p.set_rels("", &[Rel { id: "rId1".into(), kind: REL_OFFICE_DOCUMENT.into(), target: "word/document.xml".into(), external: false }]);
        p.put("customXml/item1.xml", "<x>keep me</x>", None);
        p.set_rels("word/document.xml", &[Rel { id: "rId1".into(), kind: format!("{REL}/hyperlink"), target: "https://example.com/?a=1&b=2".into(), external: true }]);
        let bytes = p.write();
        let q = Package::read(&bytes).unwrap();
        assert_eq!(q.main_part().as_deref(), Some("word/document.xml"));
        assert_eq!(q.text("customXml/item1.xml").as_deref(), Some("<x>keep me</x>"));
        assert_eq!(q.content_type("word/document.xml"), p.content_type("word/document.xml"));
        assert_eq!(q.content_type("customXml/item1.xml"), Some("application/xml"));
        let r = q.rels("word/document.xml");
        assert_eq!(r[0].target, "https://example.com/?a=1&b=2");
        assert!(r[0].external);
        assert_eq!(next_rel_id(&r), "rId2");
        assert_eq!(q.parts.iter().map(|p| &p.0).collect::<Vec<_>>(), p.parts.iter().map(|p| &p.0).collect::<Vec<_>>());
        assert_eq!(q.write(), bytes);
    }

    #[test]
    fn checked_write_enforces_exact_and_plus_one_limits() {
        fn expect_limit(result: Result<Vec<u8>, Error>, kind: LimitKind) {
            assert!(matches!(result,Err(Error::Limit {kind:actual,..}) if actual==kind));
        }

        let empty=Package::new();
        assert!(Package::read(&empty.write_checked().unwrap()).unwrap().parts.is_empty());

        let mut p=Package::new();
        p.put("tiny.bin",vec![1,2,3,4,5,6,7,8],Some("application/octet-stream"));
        let unchecked=p.write();
        let eocd=unchecked.windows(4).rposition(|w|w==b"PK\x05\x06").unwrap();
        let central=u32::from_le_bytes(unchecked[eocd+12..eocd+16].try_into().unwrap()) as u64;
        let entries=u16::from_le_bytes(unchecked[eocd+10..eocd+12].try_into().unwrap()) as u64;
        let content_types=p.content_types.to_xml().len() as u64;
        let part=8u64;
        let exact=ZipLimits {
            max_input_bytes:unchecked.len() as u64,
            max_entries:entries,
            max_central_directory_bytes:central,
            max_part_bytes:content_types.max(part),
            max_total_expanded_bytes:content_types+part,
        };
        assert!(p.write_checked_with_limits(exact).is_ok());

        let mut limits=exact;limits.max_input_bytes-=1;
        expect_limit(p.write_checked_with_limits(limits),LimitKind::InputBytes);
        let mut limits=exact;limits.max_entries-=1;
        expect_limit(p.write_checked_with_limits(limits),LimitKind::Entries);
        let mut limits=exact;limits.max_central_directory_bytes-=1;
        expect_limit(p.write_checked_with_limits(limits),LimitKind::CentralDirectoryBytes);
        let mut limits=exact;limits.max_part_bytes-=1;
        expect_limit(p.write_checked_with_limits(limits),LimitKind::PartBytes);
        let mut limits=exact;limits.max_total_expanded_bytes-=1;
        expect_limit(p.write_checked_with_limits(limits),LimitKind::TotalExpandedBytes);

        let checked=p.write_checked().unwrap();
        assert_eq!(Package::read(&checked).unwrap().get("tiny.bin"),Some(&[1,2,3,4,5,6,7,8][..]));
    }

    /// Large parts are compressed on threads: the zip is the same to the byte.
    #[test]
    fn large_parts_are_written_the_same_on_any_number_of_threads() {
        let mut seed = 7u32;
        let mut noise = |n: usize, mask: u8| -> Vec<u8> { (0..n).map(|_| { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 24) as u8 & mask }).collect() };
        let mut p = Package::new();
        for (name, size) in [("a.xml", 100), ("b.bin", LARGE_PART), ("表/c.xml", 3 * LARGE_PART + 1), ("d.xml", LARGE_PART - 1), ("e.bin", 0), ("f.bin", 2 * LARGE_PART), ("g.xml", LARGE_PART + 77)] { p.put(name, noise(size, if name.ends_with("xml") { 15 } else { 255 }), None); }
        // A name twice: the first is written, as ever.
        p.parts.push(("b.bin".into(), noise(LARGE_PART + 5, 255).into()));
        let serial = p.write_on(1);
        assert_eq!(p.pack_large(3).iter().flatten().count(), 5);
        for threads in [2, 3, 16] { assert!(p.write_on(threads) == serial, "{threads} threads"); }
        let back = Package::read(&serial).unwrap();
        assert!(back.parts == p.parts[..7]);
    }

    #[test]
    fn free_part_names() {
        let mut p = Package::new();
        p.put("word/media/image1.png", vec![1], None);
        assert_eq!(p.free_name("word/media", "image", "png"), "word/media/image2.png");
    }
}
