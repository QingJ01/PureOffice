use pureoffice_opc::{Error, LimitKind, Package, ValidatedZip, ZipLimits};
use std::io::{Cursor, Read};

fn package_bytes() -> Vec<u8> {
    let mut package = Package::new();
    package.put(
        "custom/part.bin",
        b"part".to_vec(),
        Some("application/octet-stream"),
    );
    package.write()
}

#[test]
fn baseline_accepts_a_valid_package() {
    let package = Package::read(&package_bytes()).unwrap();
    assert_eq!(
        package.parts.iter().find(|(name, _)| name == "custom/part.bin").map(|(_, bytes)| bytes.as_slice()),
        Some(b"part".as_slice())
    );
}

#[test]
fn baseline_rejects_a_prepended_archive() {
    let mut bytes = b"prefix".to_vec();
    bytes.extend_from_slice(&package_bytes());
    assert!(Package::read(&bytes).is_err());
}

#[test]
fn baseline_rejects_trailing_data() {
    let mut bytes = package_bytes();
    bytes.extend_from_slice(b"trailing");
    assert!(Package::read(&bytes).is_err());
}

#[test]
fn baseline_rejects_unsafe_part_names() {
    let mut package = Package::new();
    package.put("../escape.bin", b"x".to_vec(), None);
    assert!(Package::read(&package.write()).is_err());
}

#[test]
fn baseline_rejects_local_header_metadata_conflicts() {
    let mut package = Package::new();
    package.put("part.bin", b"x".to_vec(), None);
    let mut bytes = package.write();
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    bytes[10] ^= 1;
    assert!(Package::read(&bytes).is_err());
}

#[derive(Clone)]
struct EntrySpec {
    name: Vec<u8>,
    data: Vec<u8>,
    method: u16,
    compressed_data: Option<Vec<u8>>,
    descriptor: bool,
    descriptor_signature: bool,
    zip64_local: bool,
    zip64_central: bool,
    local_name: Option<Vec<u8>>,
    local_extra_override: Option<Vec<u8>>,
    central_extra_override: Option<Vec<u8>>,
    local_time: u16,
    central_time: u16,
    local_uncompressed: Option<u64>,
    central_uncompressed: Option<u64>,
    padding_before: usize,
}

impl EntrySpec {
    fn new(name: &str, data: &[u8]) -> Self {
        Self {
            name: name.as_bytes().to_vec(),
            data: data.to_vec(),
            method: 0,
            compressed_data: None,
            descriptor: false,
            descriptor_signature: false,
            zip64_local: false,
            zip64_central: false,
            local_name: None,
            local_extra_override: None,
            central_extra_override: None,
            local_time: 0,
            central_time: 0,
            local_uncompressed: None,
            central_uncompressed: None,
            padding_before: 0,
        }
    }

    fn deflated(name: &str, data: &[u8]) -> Self {
        let mut entry = Self::new(name, data);
        entry.method = 8;
        entry.compressed_data = Some(deflate_stored(data));
        entry
    }

    fn compressed(&self) -> &[u8] {
        self.compressed_data.as_deref().unwrap_or(&self.data)
    }
}

struct BuiltEntry<'a> {
    spec: &'a EntrySpec,
    local_offset: u64,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
}

fn archive(entries: &[EntrySpec], zip64: bool, comment: &[u8], extensible: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut built = Vec::new();
    for spec in entries {
        bytes.resize(bytes.len() + spec.padding_before, 0);
        let local_offset = bytes.len() as u64;
        let crc32 = crc32(&spec.data);
        let compressed_size = spec.compressed().len() as u64;
        let uncompressed_size = spec.local_uncompressed.unwrap_or(spec.data.len() as u64);
        let central_uncompressed = spec.central_uncompressed.unwrap_or(spec.data.len() as u64);
        let local_name = spec.local_name.as_deref().unwrap_or(&spec.name);
        let local_extra = if let Some(extra) = &spec.local_extra_override {
            extra.clone()
        } else if spec.zip64_local {
            zip64_extra(&[uncompressed_size, compressed_size])
        } else {
            Vec::new()
        };
        let flags = if spec.descriptor { 0x0008 } else { 0 };
        let version = if spec.zip64_local || spec.zip64_central { 45 } else { 20 };
        push_u32(&mut bytes, 0x04034b50);
        push_u16(&mut bytes, version);
        push_u16(&mut bytes, flags);
        push_u16(&mut bytes, spec.method);
        push_u16(&mut bytes, spec.local_time);
        push_u16(&mut bytes, 0);
        push_u32(&mut bytes, if spec.descriptor { 0 } else { crc32 });
        push_u32(&mut bytes, if spec.descriptor && !spec.zip64_local { 0 } else if spec.zip64_local { u32::MAX } else { compressed_size as u32 });
        push_u32(&mut bytes, if spec.descriptor && !spec.zip64_local { 0 } else if spec.zip64_local { u32::MAX } else { uncompressed_size as u32 });
        push_u16(&mut bytes, local_name.len() as u16);
        push_u16(&mut bytes, local_extra.len() as u16);
        bytes.extend_from_slice(local_name);
        bytes.extend_from_slice(&local_extra);
        bytes.extend_from_slice(spec.compressed());
        if spec.descriptor {
            if spec.descriptor_signature {
                push_u32(&mut bytes, 0x08074b50);
            }
            push_u32(&mut bytes, crc32);
            if spec.zip64_local {
                push_u64(&mut bytes, compressed_size);
                push_u64(&mut bytes, central_uncompressed);
            } else {
                push_u32(&mut bytes, compressed_size as u32);
                push_u32(&mut bytes, central_uncompressed as u32);
            }
        }
        built.push(BuiltEntry {
            spec,
            local_offset,
            crc32,
            compressed_size,
            uncompressed_size: central_uncompressed,
        });
    }

    let central_start = bytes.len() as u64;
    for entry in &built {
        let spec = entry.spec;
        let extra = if let Some(extra) = &spec.central_extra_override {
            extra.clone()
        } else if spec.zip64_central {
            zip64_extra(&[
                entry.uncompressed_size,
                entry.compressed_size,
                entry.local_offset,
            ])
        } else {
            Vec::new()
        };
        let version = if zip64 || spec.zip64_local || spec.zip64_central { 45 } else { 20 };
        push_u32(&mut bytes, 0x02014b50);
        push_u16(&mut bytes, version);
        push_u16(&mut bytes, version);
        push_u16(&mut bytes, if spec.descriptor { 0x0008 } else { 0 });
        push_u16(&mut bytes, spec.method);
        push_u16(&mut bytes, spec.central_time);
        push_u16(&mut bytes, 0);
        push_u32(&mut bytes, entry.crc32);
        push_u32(&mut bytes, if spec.zip64_central { u32::MAX } else { entry.compressed_size as u32 });
        push_u32(&mut bytes, if spec.zip64_central { u32::MAX } else { entry.uncompressed_size as u32 });
        push_u16(&mut bytes, spec.name.len() as u16);
        push_u16(&mut bytes, extra.len() as u16);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, if spec.zip64_central { u32::MAX } else { entry.local_offset as u32 });
        bytes.extend_from_slice(&spec.name);
        bytes.extend_from_slice(&extra);
    }
    let central_size = bytes.len() as u64 - central_start;
    if zip64 {
        let zip64_offset = bytes.len() as u64;
        push_u32(&mut bytes, 0x06064b50);
        push_u64(&mut bytes, 44 + extensible.len() as u64);
        push_u16(&mut bytes, 45);
        push_u16(&mut bytes, 45);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        push_u64(&mut bytes, entries.len() as u64);
        push_u64(&mut bytes, entries.len() as u64);
        push_u64(&mut bytes, central_size);
        push_u64(&mut bytes, central_start);
        bytes.extend_from_slice(extensible);
        push_u32(&mut bytes, 0x07064b50);
        push_u32(&mut bytes, 0);
        push_u64(&mut bytes, zip64_offset);
        push_u32(&mut bytes, 1);
    }
    push_u32(&mut bytes, 0x06054b50);
    push_u16(&mut bytes, 0);
    push_u16(&mut bytes, 0);
    push_u16(&mut bytes, if zip64 { u16::MAX } else { entries.len() as u16 });
    push_u16(&mut bytes, if zip64 { u16::MAX } else { entries.len() as u16 });
    push_u32(&mut bytes, if zip64 { u32::MAX } else { central_size as u32 });
    push_u32(&mut bytes, if zip64 { u32::MAX } else { central_start as u32 });
    push_u16(&mut bytes, comment.len() as u16);
    bytes.extend_from_slice(comment);
    bytes
}

fn zip64_extra(values: &[u64]) -> Vec<u8> {
    let mut extra = Vec::new();
    push_u16(&mut extra, 1);
    push_u16(&mut extra, (values.len() * 8) as u16);
    for value in values {
        push_u64(&mut extra, *value);
    }
    extra
}

fn deflate_stored(data: &[u8]) -> Vec<u8> {
    assert!(data.len() <= u16::MAX as usize);
    let len = data.len() as u16;
    let mut compressed = vec![1];
    push_u16(&mut compressed, len);
    push_u16(&mut compressed, !len);
    compressed.extend_from_slice(data);
    compressed
}

fn extra(tag: u16, data: &[u8]) -> Vec<u8> {
    let mut extra = Vec::new();
    push_u16(&mut extra, tag);
    push_u16(&mut extra, data.len() as u16);
    extra.extend_from_slice(data);
    extra
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 0 { crc >> 1 } else { (crc >> 1) ^ 0xedb88320 };
        }
    }
    !crc
}

fn push_u16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(bytes: &mut Vec<u8>, value: u64) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn u16_at(bytes: &[u8], pos: usize) -> u16 {
    u16::from_le_bytes([bytes[pos], bytes[pos + 1]])
}

fn u32_at(bytes: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
}

fn u64_at(bytes: &[u8], pos: usize) -> u64 {
    u64::from_le_bytes([
        bytes[pos],
        bytes[pos + 1],
        bytes[pos + 2],
        bytes[pos + 3],
        bytes[pos + 4],
        bytes[pos + 5],
        bytes[pos + 6],
        bytes[pos + 7],
    ])
}

fn eocd_offset(bytes: &[u8]) -> usize {
    bytes.windows(4).rposition(|window| window == b"PK\x05\x06").unwrap()
}

fn central_offsets(bytes: &[u8]) -> Vec<usize> {
    let eocd = eocd_offset(bytes);
    let count16 = u16_at(bytes, eocd + 10);
    let (mut pos, count) = if count16 == u16::MAX {
        let locator = eocd - 20;
        let zip64 = u64_at(bytes, locator + 8) as usize;
        (u64_at(bytes, zip64 + 48) as usize, u64_at(bytes, zip64 + 32) as usize)
    } else {
        (u32_at(bytes, eocd + 16) as usize, count16 as usize)
    };
    let mut offsets = Vec::new();
    for _ in 0..count {
        offsets.push(pos);
        let name = u16_at(bytes, pos + 28) as usize;
        let extra = u16_at(bytes, pos + 30) as usize;
        let comment = u16_at(bytes, pos + 32) as usize;
        pos += 46 + name + extra + comment;
    }
    offsets
}

fn local_data_offset(bytes: &[u8], local: usize) -> usize {
    local + 30 + u16_at(bytes, local + 26) as usize + u16_at(bytes, local + 28) as usize
}

fn unconstrained_limits() -> ZipLimits {
    ZipLimits {
        max_input_bytes: u64::MAX,
        max_entries: u64::MAX,
        max_central_directory_bytes: u64::MAX,
        max_part_bytes: u64::MAX,
        max_total_expanded_bytes: u64::MAX,
    }
}

fn assert_not_zip(bytes: &[u8]) {
    assert!(matches!(ValidatedZip::new(bytes), Err(Error::NotZip)));
}

fn assert_limit(bytes: &[u8], limits: ZipLimits, kind: LimitKind) {
    assert!(matches!(
        ValidatedZip::with_limits(bytes, limits),
        Err(Error::Limit { kind: actual, .. }) if actual == kind
    ));
}

#[test]
fn valid_unknown_parts_round_trip_and_no_comment_borrows_input() {
    let source = package_bytes();
    let validated = ValidatedZip::new(&source).unwrap();
    assert_eq!(validated.as_bytes().as_ptr(), source.as_ptr());
    let package = Package::read_validated(&validated).unwrap();
    assert_eq!(package.get("custom/part.bin"), Some(b"part".as_slice()));
    assert_eq!(package.write(), source);
}

#[test]
fn empty_zip32_and_zip64_are_accepted() {
    let zip32 = archive(&[], false, &[], &[]);
    let zip64 = archive(&[], true, &[], &[]);
    assert!(Package::read(&zip32).unwrap().parts.is_empty());
    assert!(Package::read(&zip64).unwrap().parts.is_empty());
}

#[test]
fn canonical_archives_are_read_at_offset_zero_by_detect_and_known_zero() {
    let empty32 = archive(&[], false, &[], &[]);
    let empty64 = archive(&[], true, &[], &[]);
    let tiny64 = archive(&[EntrySpec::new("tiny.bin", b"PK\x05\x06")], true, &[], &[]);
    let comment = archive(
        &[EntrySpec::new("nested.bin", b"payload PK\x05\x06 nested")],
        false,
        b"comment PK\x05\x06",
        &[],
    );

    for source in [&empty32, &empty64, &tiny64, &comment] {
        let original = source.clone();
        let validated = ValidatedZip::new(source).unwrap();
        assert_eq!(*source, original);
        let canonical = validated.as_bytes();
        let mut detected = zip::ZipArchive::new(Cursor::new(canonical)).unwrap();
        let mut known = zip::ZipArchive::with_config(
            zip::read::Config {
                archive_offset: zip::read::ArchiveOffset::Known(0),
            },
            Cursor::new(canonical),
        )
        .unwrap();
        assert_eq!(detected.offset(), 0);
        assert_eq!(known.offset(), 0);
        assert_eq!(detected.len(), known.len());

        let mut detected_entries = Vec::new();
        for index in 0..detected.len() {
            let mut file = detected.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            detected_entries.push((name, bytes));
        }
        let mut known_entries = Vec::new();
        for index in 0..known.len() {
            let mut file = known.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            known_entries.push((name, bytes));
        }
        assert_eq!(detected_entries, known_entries);
        let package = Package::read_validated(&validated).unwrap();
        if let Some((name, bytes)) = detected_entries.first() {
            assert_eq!(package.get(name), Some(bytes.as_slice()));
        } else {
            assert!(package.parts.is_empty());
        }
    }
}

#[test]
fn comment_is_canonicalized_without_mutating_source() {
    let comment = b"prefix PK\x05\x06";
    let source = archive(&[EntrySpec::new("part.bin", b"x")], false, comment, &[]);
    let original = source.clone();
    let validated = ValidatedZip::new(&source).unwrap();
    assert_eq!(source, original);
    let mut expected = source[..source.len() - comment.len()].to_vec();
    let expected_eocd = eocd_offset(&expected);
    expected[expected_eocd + 20..expected_eocd + 22].fill(0);
    assert_eq!(validated.as_bytes(), expected);
    assert_eq!(u16_at(validated.as_bytes(), eocd_offset(validated.as_bytes()) + 20), 0);
    assert_ne!(validated.as_bytes().as_ptr(), source.as_ptr());
    Package::read_validated(&validated).unwrap();
}

#[test]
fn zip64_entry_extras_are_supported_and_malformed_extras_are_rejected() {
    let mut entry = EntrySpec::new("part.bin", b"zip64");
    entry.zip64_local = true;
    entry.zip64_central = true;
    let bytes = archive(&[entry.clone()], true, &[], &[]);
    let package = Package::read(&bytes).unwrap();
    assert_eq!(package.get("part.bin"), Some(b"zip64".as_slice()));

    let mut duplicate = entry.clone();
    let correct = zip64_extra(&[5, 5, 0]);
    let mut duplicate_extra = correct.clone();
    duplicate_extra.extend_from_slice(&correct);
    duplicate.central_extra_override = Some(duplicate_extra);
    assert_not_zip(&archive(&[duplicate], true, &[], &[]));

    let mut reordered = entry;
    reordered.central_extra_override = Some(zip64_extra(&[5, 0, 5]));
    assert_not_zip(&archive(&[reordered], true, &[], &[]));

    let mut redundant = EntrySpec::new("part.bin", b"x");
    redundant.central_extra_override = Some(zip64_extra(&[1]));
    assert_not_zip(&archive(&[redundant], false, &[], &[]));

    let mut unknown = EntrySpec::new("part.bin", b"x");
    unknown.local_extra_override = Some(extra(0xcafe, b"opaque"));
    unknown.central_extra_override = Some(extra(0xcafe, b"opaque"));
    assert!(Package::read(&archive(&[unknown], false, &[], &[])).is_ok());

    let mut unicode_override = EntrySpec::new("part.bin", b"x");
    unicode_override.central_extra_override = Some(extra(0x7075, b"override"));
    assert_not_zip(&archive(&[unicode_override], false, &[], &[]));

    let mut malformed = EntrySpec::new("part.bin", b"x");
    malformed.central_extra_override = Some(vec![0x34, 0x12, 4, 0, 1]);
    assert_not_zip(&archive(&[malformed], false, &[], &[]));

    for (tag, local) in [(0x0017, false), (0x9901, true)] {
        let mut encrypted_extra = EntrySpec::new("part.bin", b"x");
        let blocked = extra(tag, b"data");
        if local {
            encrypted_extra.local_extra_override = Some(blocked);
        } else {
            encrypted_extra.central_extra_override = Some(blocked);
        }
        assert_not_zip(&archive(&[encrypted_extra], false, &[], &[]));
    }
}

#[test]
fn zip64_entry_extras_do_not_require_zip64_end_records() {
    let mut central_only = EntrySpec::deflated("central-only.bin", b"central");
    central_only.zip64_central = true;
    central_only.descriptor = true;
    central_only.descriptor_signature = true;

    let mut local_only = EntrySpec::deflated("local-only.bin", b"local");
    local_only.zip64_local = true;
    local_only.descriptor = true;

    let mut both = EntrySpec::new("both.bin", b"both");
    both.zip64_local = true;
    both.zip64_central = true;

    let bytes = archive(&[central_only, local_only, both], false, &[], &[]);
    let package = Package::read(&bytes).unwrap();
    assert_eq!(package.get("central-only.bin"), Some(b"central".as_slice()));
    assert_eq!(package.get("local-only.bin"), Some(b"local".as_slice()));
    assert_eq!(package.get("both.bin"), Some(b"both".as_slice()));
}

#[test]
fn zip64_presence_and_legacy_fields_must_agree() {
    let zip64 = archive(&[EntrySpec::new("part.bin", b"x")], true, &[], &[]);
    let eocd = eocd_offset(&zip64);
    let mut unmarked = zip64.clone();
    let central = central_offsets(&zip64);
    let cd_start = central[0] as u32;
    let cd_size = (eocd - central[0]) as u32;
    unmarked[eocd + 8..eocd + 10].copy_from_slice(&1u16.to_le_bytes());
    unmarked[eocd + 10..eocd + 12].copy_from_slice(&1u16.to_le_bytes());
    unmarked[eocd + 12..eocd + 16].copy_from_slice(&cd_size.to_le_bytes());
    unmarked[eocd + 16..eocd + 20].copy_from_slice(&cd_start.to_le_bytes());
    assert_not_zip(&unmarked);

    let mut mismatch = zip64.clone();
    mismatch[eocd + 8..eocd + 10].copy_from_slice(&0u16.to_le_bytes());
    mismatch[eocd + 10..eocd + 12].copy_from_slice(&0u16.to_le_bytes());
    assert_not_zip(&mismatch);

    let mut no_locator = archive(&[EntrySpec::new("part.bin", b"x")], false, &[], &[]);
    let ordinary_eocd = eocd_offset(&no_locator);
    no_locator[ordinary_eocd + 8..ordinary_eocd + 10].copy_from_slice(&u16::MAX.to_le_bytes());
    no_locator[ordinary_eocd + 10..ordinary_eocd + 12].copy_from_slice(&u16::MAX.to_le_bytes());
    assert_not_zip(&no_locator);
}

#[test]
fn limits_have_the_documented_defaults_and_exact_boundaries() {
    let defaults = ZipLimits::default();
    assert_eq!(defaults.max_input_bytes, 256 * 1024 * 1024);
    assert_eq!(defaults.max_entries, 16_384);
    assert_eq!(defaults.max_central_directory_bytes, 8 * 1024 * 1024);
    assert_eq!(defaults.max_part_bytes, 64 * 1024 * 1024);
    assert_eq!(defaults.max_total_expanded_bytes, 512 * 1024 * 1024);

    let one = archive(&[EntrySpec::new("one.bin", b"abc")], false, &[], &[]);
    let mut limits = unconstrained_limits();
    limits.max_input_bytes = one.len() as u64;
    assert!(ValidatedZip::with_limits(&one, limits).is_ok());
    limits.max_input_bytes -= 1;
    assert_limit(&one, limits, LimitKind::InputBytes);

    limits = unconstrained_limits();
    limits.max_entries = 1;
    assert!(ValidatedZip::with_limits(&one, limits).is_ok());
    limits.max_entries = 0;
    assert_limit(&one, limits, LimitKind::Entries);

    let cd_size = eocd_offset(&one) - u32_at(&one, eocd_offset(&one) + 16) as usize;
    limits = unconstrained_limits();
    limits.max_central_directory_bytes = cd_size as u64;
    assert!(ValidatedZip::with_limits(&one, limits).is_ok());
    limits.max_central_directory_bytes -= 1;
    assert_limit(&one, limits, LimitKind::CentralDirectoryBytes);

    limits = unconstrained_limits();
    limits.max_part_bytes = 3;
    assert!(ValidatedZip::with_limits(&one, limits).is_ok());
    limits.max_part_bytes = 2;
    assert_limit(&one, limits, LimitKind::PartBytes);

    let two = archive(
        &[EntrySpec::new("one.bin", b"abc"), EntrySpec::new("two.bin", b"de")],
        false,
        &[],
        &[],
    );
    limits = unconstrained_limits();
    limits.max_total_expanded_bytes = 5;
    assert!(ValidatedZip::with_limits(&two, limits).is_ok());
    limits.max_total_expanded_bytes = 4;
    assert_limit(&two, limits, LimitKind::TotalExpandedBytes);
}

#[test]
fn package_read_validated_checks_actual_bytes_at_small_limits() {
    let mut limits = unconstrained_limits();
    limits.max_part_bytes = 3;
    limits.max_total_expanded_bytes = 3;

    let exact = archive(&[EntrySpec::deflated("part.bin", b"abc")], false, &[], &[]);
    let validated = ValidatedZip::with_limits(&exact, limits).unwrap();
    assert_eq!(
        Package::read_validated(&validated).unwrap().get("part.bin"),
        Some(b"abc".as_slice())
    );

    limits.max_total_expanded_bytes = 10;
    let mut over = EntrySpec::deflated("part.bin", b"abcd");
    over.local_uncompressed = Some(3);
    over.central_uncompressed = Some(3);
    let over = archive(&[over], false, &[], &[]);
    let validated = ValidatedZip::with_limits(&over, limits).unwrap();
    assert!(matches!(
        Package::read_validated(&validated),
        Err(Error::Part(_))
    ));

    let mut limits = unconstrained_limits();
    limits.max_part_bytes = 10;
    limits.max_total_expanded_bytes = 3;
    let mut over_total = EntrySpec::new("over.bin", b"x");
    over_total.local_uncompressed = Some(0);
    over_total.central_uncompressed = Some(0);
    let over_total = archive(
        &[EntrySpec::deflated("exact.bin", b"abc"), over_total],
        false,
        &[],
        &[],
    );
    let validated = ValidatedZip::with_limits(&over_total, limits).unwrap();
    assert!(matches!(
        Package::read_validated(&validated),
        Err(Error::Part(_))
    ));
}

#[test]
fn zip64_extensible_data_counts_toward_central_directory_limit() {
    let bytes = archive(&[EntrySpec::new("part.bin", b"x")], true, &[], b"xyz");
    let zip64_record = u64_at(&bytes, eocd_offset(&bytes) - 12) as usize;
    let central_start = central_offsets(&bytes)[0];
    let budget = (zip64_record - central_start + 3) as u64;
    let mut limits = unconstrained_limits();
    limits.max_central_directory_bytes = budget;
    assert!(ValidatedZip::with_limits(&bytes, limits).is_ok());
    limits.max_central_directory_bytes -= 1;
    assert_limit(&bytes, limits, LimitKind::CentralDirectoryBytes);
    assert!(Package::read(&bytes).is_ok());
}

#[test]
fn declared_oversized_part_is_rejected_without_large_payload() {
    let mut entry = EntrySpec::new("large.bin", b"x");
    entry.local_uncompressed = Some(64 * 1024 * 1024 + 1);
    entry.central_uncompressed = entry.local_uncompressed;
    let bytes = archive(&[entry], false, &[], &[]);
    assert!(matches!(
        ValidatedZip::new(&bytes),
        Err(Error::Limit { kind: LimitKind::PartBytes, .. })
    ));

    let mut huge_zip64 = EntrySpec::new("huge.bin", b"x");
    huge_zip64.zip64_local = true;
    huge_zip64.zip64_central = true;
    huge_zip64.local_uncompressed = Some(u64::MAX);
    huge_zip64.central_uncompressed = Some(u64::MAX);
    let bytes = archive(&[huge_zip64], true, &[], &[]);
    assert!(matches!(
        ValidatedZip::new(&bytes),
        Err(Error::Limit { kind: LimitKind::PartBytes, .. })
    ));
}

#[test]
fn huge_zip64_record_size_and_entry_count_are_rejected_without_large_metadata() {
    let valid = archive(&[EntrySpec::new("part.bin", b"x")], true, &[], &[]);
    let eocd = eocd_offset(&valid);
    let locator = eocd - 20;
    let record = u64_at(&valid, locator + 8) as usize;

    let mut huge_record = valid.clone();
    huge_record[record + 4..record + 12].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_not_zip(&huge_record);

    let mut huge_count = valid;
    huge_count[record + 24..record + 32].copy_from_slice(&u64::MAX.to_le_bytes());
    huge_count[record + 32..record + 40].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_limit(
        &huge_count,
        ZipLimits::default(),
        LimitKind::Entries,
    );
}

#[test]
fn signed_unsigned_and_zip64_data_descriptors_round_trip() {
    for (zip64, signed) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut entry = EntrySpec::deflated("descriptor.bin", b"payload");
        entry.descriptor = true;
        entry.descriptor_signature = signed;
        entry.zip64_local = zip64;
        entry.zip64_central = zip64;
        let bytes = archive(&[entry], zip64, &[], &[]);
        let package = Package::read(&bytes).unwrap();
        assert_eq!(package.get("descriptor.bin"), Some(b"payload".as_slice()));
    }

    let mut invalid_descriptor = EntrySpec::deflated("descriptor.bin", b"payload");
    invalid_descriptor.descriptor = true;
    let mut bytes = archive(&[invalid_descriptor], false, &[], &[]);
    let central = central_offsets(&bytes)[0];
    let compressed_size = u32_at(&bytes, central + 20) as usize;
    let descriptor = local_data_offset(&bytes, 0) + compressed_size;
    bytes[descriptor] ^= 1;
    assert_not_zip(&bytes);
}

#[test]
fn under_and_over_declared_sizes_and_bad_crc_are_part_errors() {
    for size in [2, 4] {
        let mut entry = EntrySpec::new("part.bin", b"abc");
        entry.local_uncompressed = Some(size);
        entry.central_uncompressed = Some(size);
        let bytes = archive(&[entry], false, &[], &[]);
        assert!(matches!(Package::read(&bytes), Err(Error::Part(_))));
    }

    let mut bytes = archive(&[EntrySpec::new("part.bin", b"payload")], false, &[], &[]);
    let central = central_offsets(&bytes)[0];
    let local = u32_at(&bytes, central + 42) as usize;
    let data = local_data_offset(&bytes, local);
    bytes[data] ^= 1;
    assert!(matches!(Package::read(&bytes), Err(Error::Part(_))));
}

#[test]
fn deflate_under_and_over_declared_sizes_and_bad_crc_are_part_errors() {
    for size in [2, 4] {
        let mut entry = EntrySpec::deflated("part.bin", b"abc");
        entry.local_uncompressed = Some(size);
        entry.central_uncompressed = Some(size);
        let bytes = archive(&[entry], false, &[], &[]);
        assert!(matches!(Package::read(&bytes), Err(Error::Part(_))));
    }

    let mut bytes = archive(&[EntrySpec::deflated("part.bin", b"payload")], false, &[], &[]);
    let central = central_offsets(&bytes)[0];
    let local = u32_at(&bytes, central + 42) as usize;
    let crc = u32_at(&bytes, central + 16) ^ 1;
    bytes[central + 16..central + 20].copy_from_slice(&crc.to_le_bytes());
    bytes[local + 14..local + 18].copy_from_slice(&crc.to_le_bytes());
    assert!(matches!(Package::read(&bytes), Err(Error::Part(_))));
}

#[test]
fn malformed_central_record_after_eocd_acceptance_does_not_fall_back() {
    let mut nested_eocd = vec![0u8; 22];
    nested_eocd[..4].copy_from_slice(b"PK\x05\x06");
    let mut entry = EntrySpec::new("part.bin", &nested_eocd);
    entry.central_extra_override = Some(extra(0x5455, &[]));
    let bytes = archive(&[entry], false, &[], &[]);
    let validated = ValidatedZip::new(&bytes).unwrap();

    assert!(zip::ZipArchive::new(Cursor::new(validated.as_bytes())).is_err());
    assert!(matches!(
        Package::read_validated(&validated),
        Err(Error::NotZip)
    ));
}

#[test]
fn directory_entries_are_read_and_crc_checked() {
    let mut bytes = archive(&[EntrySpec::new("folder/", b"payload")], false, &[], &[]);
    let central = central_offsets(&bytes)[0];
    let local = u32_at(&bytes, central + 42) as usize;
    let data = local_data_offset(&bytes, local);
    bytes[data] ^= 1;
    assert!(matches!(Package::read(&bytes), Err(Error::Part(_))));

    let directory = archive(&[EntrySpec::new("folder/", b"x")], false, &[], &[]);
    let mut limits = unconstrained_limits();
    limits.max_total_expanded_bytes = 0;
    assert_limit(&directory, limits, LimitKind::TotalExpandedBytes);
}

#[test]
fn complete_eocd_candidates_trailing_and_leading_bytes_are_rejected() {
    let mut fake = vec![0u8; 22];
    fake[..4].copy_from_slice(b"PK\x05\x06");
    fake[4..6].copy_from_slice(&1u16.to_le_bytes());
    let ambiguous = archive(&[EntrySpec::new("part.bin", b"x")], false, &fake, &[]);
    assert_not_zip(&ambiguous);

    let mut trailing = archive(&[EntrySpec::new("part.bin", b"x")], false, &[], &[]);
    trailing.extend_from_slice(b"tail");
    assert_not_zip(&trailing);

    let mut leading = b"prefix".to_vec();
    leading.extend_from_slice(&archive(&[EntrySpec::new("part.bin", b"x")], false, &[], &[]));
    assert_not_zip(&leading);
}

#[test]
fn central_directory_counts_disks_and_offsets_are_strict() {
    let valid = archive(&[EntrySpec::new("part.bin", b"x")], false, &[], &[]);
    let eocd = eocd_offset(&valid);
    let mut mismatch = valid.clone();
    mismatch[eocd + 8..eocd + 10].copy_from_slice(&2u16.to_le_bytes());
    assert_not_zip(&mismatch);

    let mut actual_count_mismatch = valid.clone();
    actual_count_mismatch[eocd + 8..eocd + 10].copy_from_slice(&2u16.to_le_bytes());
    actual_count_mismatch[eocd + 10..eocd + 12].copy_from_slice(&2u16.to_le_bytes());
    assert_not_zip(&actual_count_mismatch);

    let mut cd_mismatch = valid.clone();
    let cd_size = u32_at(&cd_mismatch, eocd + 12);
    cd_mismatch[eocd + 12..eocd + 16].copy_from_slice(&(cd_size - 1).to_le_bytes());
    assert_not_zip(&cd_mismatch);

    let mut multi_disk = valid.clone();
    multi_disk[eocd + 4..eocd + 6].copy_from_slice(&1u16.to_le_bytes());
    assert_not_zip(&multi_disk);

    let zip64 = archive(&[EntrySpec::new("part.bin", b"x")], true, &[], &[]);
    let zip64_eocd = eocd_offset(&zip64);
    let locator = zip64_eocd - 20;
    let zip64_record = u64_at(&zip64, locator + 8) as usize;
    let mut overflow = zip64.clone();
    overflow[zip64_record + 48..zip64_record + 56].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_not_zip(&overflow);
    let mut multi_disk64 = zip64;
    multi_disk64[locator + 16..locator + 20].copy_from_slice(&2u32.to_le_bytes());
    assert_not_zip(&multi_disk64);
}

#[test]
fn encryption_unsupported_methods_and_unsafe_paths_are_rejected() {
    let mut encrypted = archive(&[EntrySpec::new("part.bin", b"x")], false, &[], &[]);
    let central = central_offsets(&encrypted)[0];
    let local = u32_at(&encrypted, central + 42) as usize;
    encrypted[central + 8..central + 10].copy_from_slice(&1u16.to_le_bytes());
    encrypted[local + 6..local + 8].copy_from_slice(&1u16.to_le_bytes());
    assert_not_zip(&encrypted);

    let mut unsupported = archive(&[EntrySpec::new("part.bin", b"x")], false, &[], &[]);
    let central = central_offsets(&unsupported)[0];
    let local = u32_at(&unsupported, central + 42) as usize;
    unsupported[central + 10..central + 12].copy_from_slice(&12u16.to_le_bytes());
    unsupported[local + 8..local + 10].copy_from_slice(&12u16.to_le_bytes());
    assert_not_zip(&unsupported);

    for name in ["", "../x", "/x", "a\\b", "a:b", "a//b", "a/./b", "a/../b"] {
        let bytes = archive(&[EntrySpec::new(name, b"x")], false, &[], &[]);
        assert_not_zip(&bytes);
    }
}

#[test]
fn duplicate_names_file_ancestors_and_local_range_conflicts_are_rejected() {
    assert_not_zip(&archive(
        &[EntrySpec::new("same.bin", b"a"), EntrySpec::new("same.bin", b"b")],
        false,
        &[],
        &[],
    ));
    assert_not_zip(&archive(
        &[EntrySpec::new("a", b"x"), EntrySpec::new("a/b", b"y")],
        false,
        &[],
        &[],
    ));
    assert_not_zip(&archive(
        &[EntrySpec::new("a/", b""), EntrySpec::new("a", b"")],
        false,
        &[],
        &[],
    ));

    let mut gap_entries = [EntrySpec::new("first", b"a"), EntrySpec::new("second", b"b")];
    gap_entries[1].padding_before = 1;
    assert_not_zip(&archive(&gap_entries, false, &[], &[]));

    let mut overlap = archive(
        &[EntrySpec::new("first", b"a"), EntrySpec::new("second", b"b")],
        false,
        &[],
        &[],
    );
    let central = central_offsets(&overlap);
    let first_local = u32_at(&overlap, central[0] + 42);
    overlap[central[1] + 42..central[1] + 46].copy_from_slice(&first_local.to_le_bytes());
    assert_not_zip(&overlap);

    for local_byte in [6, 8, 10, 12, 14, 30] {
        let mut local_conflict = archive(&[EntrySpec::new("part.bin", b"x")], false, &[], &[]);
        local_conflict[local_byte] ^= 1;
        assert_not_zip(&local_conflict);
    }
}
