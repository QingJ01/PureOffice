use std::borrow::Cow;
use std::io::Cursor;

use crate::Error;

const EOCD: &[u8; 4] = b"PK\x05\x06";
const ZIP64_EOCD: &[u8; 4] = b"PK\x06\x06";
const ZIP64_LOCATOR: &[u8; 4] = b"PK\x06\x07";
const CENTRAL: &[u8; 4] = b"PK\x01\x02";
const LOCAL: &[u8; 4] = b"PK\x03\x04";
const DESCRIPTOR: &[u8; 4] = b"PK\x07\x08";

/// Resource budgets checked while structurally validating a ZIP archive.
///
/// Defaults are 256 MiB input, 16,384 entries, 8 MiB central-directory metadata (including ZIP64
/// extensible data), 64 MiB per part, and 512 MiB total declared expansion. These are format-level
/// byte/count budgets, not process-memory/RSS limits; they do not validate XML or document semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZipLimits {
    /// Maximum compressed archive input length in bytes.
    pub max_input_bytes: u64,
    /// Maximum number of central-directory entries.
    pub max_entries: u64,
    /// Maximum central-directory size plus ZIP64 extensible data, in bytes.
    pub max_central_directory_bytes: u64,
    /// Maximum declared and, during package reads, actual uncompressed bytes in one ZIP entry.
    pub max_part_bytes: u64,
    /// Maximum declared and, during package reads, actual uncompressed bytes across all ZIP entries.
    pub max_total_expanded_bytes: u64,
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 256 * 1024 * 1024,
            max_entries: 16_384,
            max_central_directory_bytes: 8 * 1024 * 1024,
            max_part_bytes: 64 * 1024 * 1024,
            max_total_expanded_bytes: 512 * 1024 * 1024,
        }
    }
}

/// The ZIP budget exceeded during preflight or bounded package reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    /// Compressed input bytes.
    InputBytes,
    /// Central-directory entries.
    Entries,
    /// Central-directory bytes plus ZIP64 extensible data.
    CentralDirectoryBytes,
    /// Uncompressed bytes in one part.
    PartBytes,
    /// Total uncompressed bytes across all parts.
    TotalExpandedBytes,
}

#[derive(Clone, Debug)]
pub(crate) struct ValidatedEntry {
    pub(crate) name: String,
    pub(crate) flags: u16,
    pub(crate) method: u16,
    pub(crate) modified_time: u16,
    pub(crate) modified_date: u16,
    pub(crate) crc32: u32,
    pub(crate) compressed_size: u64,
    pub(crate) uncompressed_size: u64,
    pub(crate) local_offset: u64,
    pub(crate) is_dir: bool,
}

/// A structurally validated ZIP byte slice, borrowed unless its archive comment was removed.
///
/// Preflight checks archive and record geometry, local headers, descriptors, names, and declared
/// expansion budgets before a ZIP reader is constructed. It does not decompress parts, verify
/// actual expanded sizes or CRCs, validate XML, or establish document semantics; use
/// [`crate::Package::read_validated`] for bounded reads of every part and CRC verification.
///
/// The strict compatibility policy rejects nonzero archive offsets/prefixes, trailing bytes,
/// ambiguous end records, multi-disk archives, compression methods other than Stored/Deflate,
/// encryption/unsupported flags, Unicode-path overrides, and invalid or conflicting part paths.
pub struct ValidatedZip<'a> {
    bytes: Cow<'a, [u8]>,
    limits: ZipLimits,
    pub(crate) entries: Vec<ValidatedEntry>,
}

impl<'a> ValidatedZip<'a> {
    /// Structurally validate `bytes` using [`ZipLimits::default`].
    pub fn new(bytes: &'a [u8]) -> Result<Self, Error> {
        Self::with_limits(bytes, ZipLimits::default())
    }

    /// Structurally validate `bytes` using explicit input, metadata, and expansion budgets.
    ///
    /// Expansion budgets are checked against central-directory declarations here; actual output
    /// size and CRC verification require [`crate::Package::read_validated`].
    pub fn with_limits(bytes: &'a [u8], limits: ZipLimits) -> Result<Self, Error> {
        let input_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        check_limit(LimitKind::InputBytes, limits.max_input_bytes, input_len)?;
        let layout = parse_layout(bytes, limits)?;
        let entries = parse_entries(bytes, &layout, limits)?;
        validate_paths(&entries)?;
        validate_local_records(bytes, layout.cd_start, &entries)?;

        let canonical = if layout.comment_len == 0 {
            Cow::Borrowed(bytes)
        } else {
            let canonical_len = layout.eocd + 22;
            let mut copy = Vec::new();
            copy.try_reserve_exact(canonical_len).map_err(|_| Error::NotZip)?;
            copy.extend_from_slice(&bytes[..canonical_len]);
            copy[layout.eocd + 20..layout.eocd + 22].fill(0);
            Cow::Owned(copy)
        };

        Ok(Self { bytes: canonical, limits, entries })
    }

    /// Return the canonical validated bytes. Any archive comment has been removed and the EOCD
    /// comment length cleared; without a comment, this is the original borrowed slice.
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_ref()
    }

    pub(crate) fn limits(&self) -> ZipLimits {
        self.limits
    }

    // zip 9.4.2's finder accepts this geometry at offset zero: canonicalization leaves the sole
    // EOCD as the final 22 bytes; ZIP32 nonempty archives have a central signature at its exact
    // declared offset, while an empty ZIP32 has zero count/size/offset. ZIP64 record, locator,
    // central directory, and EOCD are exactly adjacent, with matching single-disk fields and
    // lengths; count * 46 is bounded by the directory size. Detect resolves the same layout to
    // offset zero. The directory abuts the end record, so a later central-decoder error does not
    // trigger 9.4.2's fallback to an earlier EOCD. Re-check this finder contract on zip upgrades.
    pub(crate) fn archive(&self) -> Result<zip::ZipArchive<Cursor<&[u8]>>, Error> {
        zip::ZipArchive::with_config(
            zip::read::Config {
                archive_offset: zip::read::ArchiveOffset::Known(0),
            },
            Cursor::new(self.bytes.as_ref()),
        )
        .map_err(|_| Error::NotZip)
    }
}

struct Layout {
    eocd: usize,
    comment_len: u16,
    cd_start: usize,
    cd_end: usize,
    count: usize,
}

struct CentralRecord<'a> {
    name: &'a [u8],
    flags: u16,
    method: u16,
    modified_time: u16,
    modified_date: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_offset: u64,
    is_dir: bool,
}

fn check_limit(kind: LimitKind, limit: u64, actual: u64) -> Result<(), Error> {
    if actual > limit {
        Err(Error::Limit { kind, limit, actual })
    } else {
        Ok(())
    }
}

fn parse_layout(bytes: &[u8], limits: ZipLimits) -> Result<Layout, Error> {
    let eocd = find_eocd(bytes)?;
    let comment_len = u16_at(bytes, eocd + 20)?;
    let disk = u16_at(bytes, eocd + 4)?;
    let cd_disk = u16_at(bytes, eocd + 6)?;
    let disk_count = u16_at(bytes, eocd + 8)?;
    let total_count = u16_at(bytes, eocd + 10)?;
    let cd_size32 = u32_at(bytes, eocd + 12)?;
    let cd_offset32 = u32_at(bytes, eocd + 16)?;
    if disk != 0 || cd_disk != 0 || disk_count != total_count {
        return Err(Error::NotZip);
    }

    let classic_sentinel = disk_count == u16::MAX
        || total_count == u16::MAX
        || cd_size32 == u32::MAX
        || cd_offset32 == u32::MAX;
    let locator_pos = eocd.checked_sub(20);
    let has_locator = locator_pos.is_some_and(|p| signature(bytes, p, ZIP64_LOCATOR));
    if has_locator != classic_sentinel {
        return Err(Error::NotZip);
    }

    let (cd_start_u64, cd_size, count_u64) = if has_locator {
        let locator = locator_pos.ok_or(Error::NotZip)?;
        if u32_at(bytes, locator + 4)? != 0 || u32_at(bytes, locator + 16)? != 1 {
            return Err(Error::NotZip);
        }
        let zip64_offset = u64_at(bytes, locator + 8)?;
        let zip64_start = usize::try_from(zip64_offset).map_err(|_| Error::NotZip)?;
        if !signature(bytes, zip64_start, ZIP64_EOCD) {
            return Err(Error::NotZip);
        }
        let record_size = u64_at(bytes, zip64_start + 4)?;
        if record_size < 44 {
            return Err(Error::NotZip);
        }
        let record_end_u64 = zip64_offset
            .checked_add(12)
            .and_then(|v| v.checked_add(record_size))
            .ok_or(Error::NotZip)?;
        if record_end_u64 != locator as u64 {
            return Err(Error::NotZip);
        }
        let zip64_disk = u32_at(bytes, zip64_start + 16)?;
        let zip64_cd_disk = u32_at(bytes, zip64_start + 20)?;
        let zip64_disk_count = u64_at(bytes, zip64_start + 24)?;
        let zip64_total_count = u64_at(bytes, zip64_start + 32)?;
        let zip64_cd_size = u64_at(bytes, zip64_start + 40)?;
        let zip64_cd_offset = u64_at(bytes, zip64_start + 48)?;
        if zip64_disk != 0 || zip64_cd_disk != 0 || zip64_disk_count != zip64_total_count {
            return Err(Error::NotZip);
        }
        if (disk_count != u16::MAX && disk_count as u64 != zip64_disk_count)
            || (total_count != u16::MAX && total_count as u64 != zip64_total_count)
            || (cd_size32 != u32::MAX && cd_size32 as u64 != zip64_cd_size)
            || (cd_offset32 != u32::MAX && cd_offset32 as u64 != zip64_cd_offset)
        {
            return Err(Error::NotZip);
        }
        let extensible_size = record_size - 44;
        let central_budget = zip64_cd_size
            .checked_add(extensible_size)
            .ok_or(Error::NotZip)?;
        check_limit(
            LimitKind::CentralDirectoryBytes,
            limits.max_central_directory_bytes,
            central_budget,
        )?;
        (zip64_cd_offset, zip64_cd_size, zip64_total_count)
    } else {
        let cd_size = cd_size32 as u64;
        check_limit(
            LimitKind::CentralDirectoryBytes,
            limits.max_central_directory_bytes,
            cd_size,
        )?;
        (cd_offset32 as u64, cd_size, total_count as u64)
    };
    check_limit(LimitKind::Entries, limits.max_entries, count_u64)?;
    let minimum_cd = count_u64.checked_mul(46).ok_or(Error::NotZip)?;
    if minimum_cd > cd_size {
        return Err(Error::NotZip);
    }
    if count_u64 == 0 && (cd_size != 0 || cd_start_u64 != 0) {
        return Err(Error::NotZip);
    }

    let cd_end_u64 = cd_start_u64.checked_add(cd_size).ok_or(Error::NotZip)?;
    let expected_cd_end = if has_locator {
        let locator = locator_pos.ok_or(Error::NotZip)?;
        let zip64_offset = u64_at(bytes, locator + 8)?;
        usize::try_from(zip64_offset).map_err(|_| Error::NotZip)? as u64
    } else {
        eocd as u64
    };
    if cd_end_u64 != expected_cd_end {
        return Err(Error::NotZip);
    }
    let cd_start = usize::try_from(cd_start_u64).map_err(|_| Error::NotZip)?;
    let cd_end = usize::try_from(cd_end_u64).map_err(|_| Error::NotZip)?;
    if cd_end > bytes.len() || cd_start > cd_end {
        return Err(Error::NotZip);
    }
    let count = usize::try_from(count_u64).map_err(|_| Error::NotZip)?;
    Ok(Layout { eocd, comment_len, cd_start, cd_end, count })
}

fn find_eocd(bytes: &[u8]) -> Result<usize, Error> {
    if bytes.len() < 22 {
        return Err(Error::NotZip);
    }
    let first = bytes.len().saturating_sub(22 + u16::MAX as usize);
    let last = bytes.len() - 22;
    let mut candidate = None;
    for pos in first..=last {
        if !signature(bytes, pos, EOCD) {
            continue;
        }
        let comment_len = u16_at(bytes, pos + 20)? as usize;
        let ends_at_eof = pos.checked_add(22 + comment_len) == Some(bytes.len());
        if ends_at_eof && candidate.replace(pos).is_some() {
            return Err(Error::NotZip);
        }
        if ends_at_eof {
            candidate = Some(pos);
        }
    }
    candidate.ok_or(Error::NotZip)
}

fn parse_entries(bytes: &[u8], layout: &Layout, limits: ZipLimits) -> Result<Vec<ValidatedEntry>, Error> {
    let mut pos = layout.cd_start;
    let mut total = 0u64;
    for _ in 0..layout.count {
        let (record, next) = parse_central(bytes, pos, layout.cd_end)?;
        validate_name_bytes(record.name)?;
        check_limit(LimitKind::PartBytes, limits.max_part_bytes, record.uncompressed_size)?;
        total = total.checked_add(record.uncompressed_size).ok_or({
            Error::Limit {
                kind: LimitKind::TotalExpandedBytes,
                limit: limits.max_total_expanded_bytes,
                actual: u64::MAX,
            }
        })?;
        check_limit(LimitKind::TotalExpandedBytes, limits.max_total_expanded_bytes, total)?;
        pos = next;
    }
    if pos != layout.cd_end {
        return Err(Error::NotZip);
    }

    let mut entries = Vec::new();
    entries.try_reserve_exact(layout.count).map_err(|_| Error::NotZip)?;
    pos = layout.cd_start;
    for _ in 0..layout.count {
        let (record, next) = parse_central(bytes, pos, layout.cd_end)?;
        let name = std::str::from_utf8(record.name).map_err(|_| Error::NotZip)?;
        let mut owned_name = String::new();
        owned_name.try_reserve_exact(name.len()).map_err(|_| Error::NotZip)?;
        owned_name.push_str(name);
        entries.push(ValidatedEntry {
            name: owned_name,
            flags: record.flags,
            method: record.method,
            modified_time: record.modified_time,
            modified_date: record.modified_date,
            crc32: record.crc32,
            compressed_size: record.compressed_size,
            uncompressed_size: record.uncompressed_size,
            local_offset: record.local_offset,
            is_dir: record.is_dir,
        });
        pos = next;
    }
    Ok(entries)
}

fn parse_central<'a>(
    bytes: &'a [u8],
    pos: usize,
    cd_end: usize,
) -> Result<(CentralRecord<'a>, usize), Error> {
    let fixed_end = pos.checked_add(46).ok_or(Error::NotZip)?;
    let fixed = bytes.get(pos..fixed_end).filter(|_| fixed_end <= cd_end).ok_or(Error::NotZip)?;
    if &fixed[..4] != CENTRAL {
        return Err(Error::NotZip);
    }
    let flags = u16_at(fixed, 8)?;
    let method = u16_at(fixed, 10)?;
    let modified_time = u16_at(fixed, 12)?;
    let modified_date = u16_at(fixed, 14)?;
    let crc32 = u32_at(fixed, 16)?;
    let compressed32 = u32_at(fixed, 20)?;
    let uncompressed32 = u32_at(fixed, 24)?;
    let name_len = u16_at(fixed, 28)? as usize;
    let extra_len = u16_at(fixed, 30)? as usize;
    let comment_len = u16_at(fixed, 32)? as usize;
    let disk_start = u16_at(fixed, 34)?;
    let local_offset32 = u32_at(fixed, 42)?;
    if disk_start != 0 {
        return Err(Error::NotZip);
    }
    let variable_len = name_len
        .checked_add(extra_len)
        .and_then(|v| v.checked_add(comment_len))
        .ok_or(Error::NotZip)?;
    let next = fixed_end.checked_add(variable_len).ok_or(Error::NotZip)?;
    if next > cd_end || name_len == 0 {
        return Err(Error::NotZip);
    }
    let name_start = fixed_end;
    let extra_start = name_start.checked_add(name_len).ok_or(Error::NotZip)?;
    let comment_start = extra_start.checked_add(extra_len).ok_or(Error::NotZip)?;
    let name = bytes.get(name_start..extra_start).ok_or(Error::NotZip)?;
    let extra = bytes.get(extra_start..comment_start).ok_or(Error::NotZip)?;
    let need_uncompressed = uncompressed32 == u32::MAX;
    let need_compressed = compressed32 == u32::MAX;
    let need_offset = local_offset32 == u32::MAX;
    let zip64_values = parse_extra(
        extra,
        need_uncompressed,
        need_compressed,
        need_offset,
    )?;
    let uncompressed_size = if need_uncompressed {
        zip64_values.uncompressed.ok_or(Error::NotZip)?
    } else {
        uncompressed32 as u64
    };
    let compressed_size = if need_compressed {
        zip64_values.compressed.ok_or(Error::NotZip)?
    } else {
        compressed32 as u64
    };
    let local_offset = if need_offset {
        zip64_values.offset.ok_or(Error::NotZip)?
    } else {
        local_offset32 as u64
    };
    validate_flags_method(flags, method)?;
    let is_dir = validate_name_bytes(name)?;
    Ok((
        CentralRecord {
            name,
            flags,
            method,
            modified_time,
            modified_date,
            crc32,
            compressed_size,
            uncompressed_size,
            local_offset,
            is_dir,
        },
        next,
    ))
}

#[derive(Default)]
struct Zip64Values {
    uncompressed: Option<u64>,
    compressed: Option<u64>,
    offset: Option<u64>,
}

fn parse_extra(
    extra: &[u8],
    need_uncompressed: bool,
    need_compressed: bool,
    need_offset: bool,
) -> Result<Zip64Values, Error> {
    let mut pos = 0usize;
    let mut zip64 = None;
    while pos < extra.len() {
        let header_end = pos.checked_add(4).ok_or(Error::NotZip)?;
        let header = extra.get(pos..header_end).ok_or(Error::NotZip)?;
        let tag = u16_at(header, 0)?;
        let len = u16_at(header, 2)? as usize;
        let data_start = header_end;
        let data_end = data_start.checked_add(len).ok_or(Error::NotZip)?;
        let data = extra.get(data_start..data_end).ok_or(Error::NotZip)?;
        if matches!(tag, 0x0017 | 0x7075 | 0x9901) {
            return Err(Error::NotZip);
        }
        if tag == 0x0001 {
            if zip64.is_some()
                || !(need_uncompressed || need_compressed || need_offset)
            {
                return Err(Error::NotZip);
            }
            let required = (if need_uncompressed { 8 } else { 0 })
                + (if need_compressed { 8 } else { 0 })
                + (if need_offset { 8 } else { 0 });
            if data.len() != required {
                return Err(Error::NotZip);
            }
            let mut value_pos = 0usize;
            let mut values = Zip64Values::default();
            if need_uncompressed {
                values.uncompressed = Some(u64_at(data, value_pos)?);
                value_pos += 8;
            }
            if need_compressed {
                values.compressed = Some(u64_at(data, value_pos)?);
                value_pos += 8;
            }
            if need_offset {
                values.offset = Some(u64_at(data, value_pos)?);
            }
            zip64 = Some(values);
        }
        pos = data_end;
    }
    if pos != extra.len() {
        return Err(Error::NotZip);
    }
    match (need_uncompressed || need_compressed || need_offset, zip64) {
        (true, Some(values)) => Ok(values),
        (false, None) => Ok(Zip64Values::default()),
        _ => Err(Error::NotZip),
    }
}

fn validate_flags_method(flags: u16, method: u16) -> Result<(), Error> {
    let method_flags = match method {
        0 => 0,
        8 => 0x0006,
        _ => return Err(Error::NotZip),
    };
    let allowed = method_flags | 0x0008 | 0x0800;
    if flags & !allowed != 0 {
        return Err(Error::NotZip);
    }
    Ok(())
}

fn validate_name_bytes(name: &[u8]) -> Result<bool, Error> {
    let text = std::str::from_utf8(name).map_err(|_| Error::NotZip)?;
    if name.is_empty()
        || name.contains(&0)
        || text.contains('\\')
        || text.contains(':')
        || text.starts_with('/')
    {
        return Err(Error::NotZip);
    }
    let is_dir = name.last() == Some(&b'/');
    let path = if is_dir { &name[..name.len() - 1] } else { name };
    if path.is_empty() {
        return Err(Error::NotZip);
    }
    for component in path.split(|b| *b == b'/') {
        if component.is_empty() || component == b"." || component == b".." {
            return Err(Error::NotZip);
        }
    }
    Ok(is_dir)
}

fn validate_paths(entries: &[ValidatedEntry]) -> Result<(), Error> {
    let mut paths = Vec::new();
    paths.try_reserve_exact(entries.len()).map_err(|_| Error::NotZip)?;
    for entry in entries {
        let path = if entry.is_dir {
            &entry.name[..entry.name.len() - 1]
        } else {
            &entry.name
        };
        let mut owned = String::new();
        owned.try_reserve_exact(path.len()).map_err(|_| Error::NotZip)?;
        owned.push_str(path);
        paths.push((owned, entry.is_dir));
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    for pair in paths.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(Error::NotZip);
        }
    }
    for (path, is_dir) in &paths {
        if *is_dir {
            continue;
        }
        let mut prefix = String::new();
        prefix.try_reserve_exact(path.len() + 1).map_err(|_| Error::NotZip)?;
        prefix.push_str(path);
        prefix.push('/');
        let next = paths.partition_point(|(candidate, _)| candidate.as_str() < prefix.as_str());
        if paths.get(next).is_some_and(|(candidate, _)| candidate.starts_with(&prefix)) {
            return Err(Error::NotZip);
        }
    }
    Ok(())
}

fn validate_local_records(
    bytes: &[u8],
    cd_start: usize,
    entries: &[ValidatedEntry],
) -> Result<(), Error> {
    let mut order = Vec::new();
    order.try_reserve_exact(entries.len()).map_err(|_| Error::NotZip)?;
    order.extend(0..entries.len());
    order.sort_by_key(|index| entries[*index].local_offset);
    if entries.is_empty() {
        return if cd_start == 0 { Ok(()) } else { Err(Error::NotZip) };
    }
    if entries[order[0]].local_offset != 0 {
        return Err(Error::NotZip);
    }
    for pair in order.windows(2) {
        if entries[pair[0]].local_offset == entries[pair[1]].local_offset {
            return Err(Error::NotZip);
        }
    }
    for (order_pos, index) in order.iter().enumerate() {
        let entry = &entries[*index];
        let local_offset = usize::try_from(entry.local_offset).map_err(|_| Error::NotZip)?;
        let boundary = if let Some(next_index) = order.get(order_pos + 1) {
            usize::try_from(entries[*next_index].local_offset).map_err(|_| Error::NotZip)?
        } else {
            cd_start
        };
        if local_offset >= boundary || boundary > cd_start {
            return Err(Error::NotZip);
        }
        let fixed_end = local_offset.checked_add(30).ok_or(Error::NotZip)?;
        let fixed = bytes.get(local_offset..fixed_end).filter(|_| fixed_end <= boundary).ok_or(Error::NotZip)?;
        if &fixed[..4] != LOCAL {
            return Err(Error::NotZip);
        }
        let flags = u16_at(fixed, 6)?;
        let method = u16_at(fixed, 8)?;
        let modified_time = u16_at(fixed, 10)?;
        let modified_date = u16_at(fixed, 12)?;
        let crc32 = u32_at(fixed, 14)?;
        let compressed32 = u32_at(fixed, 18)?;
        let uncompressed32 = u32_at(fixed, 22)?;
        let name_len = u16_at(fixed, 26)? as usize;
        let extra_len = u16_at(fixed, 28)? as usize;
        if flags != entry.flags
            || method != entry.method
            || modified_time != entry.modified_time
            || modified_date != entry.modified_date
        {
            return Err(Error::NotZip);
        }
        let name_start = fixed_end;
        let extra_start = name_start.checked_add(name_len).ok_or(Error::NotZip)?;
        let data_start = extra_start.checked_add(extra_len).ok_or(Error::NotZip)?;
        if data_start > boundary {
            return Err(Error::NotZip);
        }
        let name = bytes.get(name_start..extra_start).ok_or(Error::NotZip)?;
        if name != entry.name.as_bytes() {
            return Err(Error::NotZip);
        }
        let extra = bytes.get(extra_start..data_start).ok_or(Error::NotZip)?;
        let need_uncompressed = uncompressed32 == u32::MAX;
        let need_compressed = compressed32 == u32::MAX;
        let zip64_values = parse_extra(extra, need_uncompressed, need_compressed, false)?;
        let local_uncompressed = if need_uncompressed {
            zip64_values.uncompressed.ok_or(Error::NotZip)?
        } else {
            uncompressed32 as u64
        };
        let local_compressed = if need_compressed {
            zip64_values.compressed.ok_or(Error::NotZip)?
        } else {
            compressed32 as u64
        };
        let has_descriptor = flags & 0x0008 != 0;
        if has_descriptor {
            if (crc32 != 0 && crc32 != entry.crc32)
                || (local_compressed != 0 && local_compressed != entry.compressed_size)
                || (local_uncompressed != 0 && local_uncompressed != entry.uncompressed_size)
            {
                return Err(Error::NotZip);
            }
        } else if crc32 != entry.crc32
            || local_compressed != entry.compressed_size
            || local_uncompressed != entry.uncompressed_size
        {
            return Err(Error::NotZip);
        }
        let compressed_end = (data_start as u64)
            .checked_add(entry.compressed_size)
            .ok_or(Error::NotZip)?;
        if compressed_end > boundary as u64 {
            return Err(Error::NotZip);
        }
        let compressed_end = usize::try_from(compressed_end).map_err(|_| Error::NotZip)?;
        if has_descriptor {
            let descriptor64 = need_uncompressed || need_compressed;
            let signed = descriptor_matches(bytes, compressed_end, boundary, entry, descriptor64, true);
            let unsigned = descriptor_matches(bytes, compressed_end, boundary, entry, descriptor64, false);
            if signed == unsigned {
                return Err(Error::NotZip);
            }
        } else if compressed_end != boundary {
            return Err(Error::NotZip);
        }
    }
    Ok(())
}

fn descriptor_matches(
    bytes: &[u8],
    start: usize,
    end: usize,
    entry: &ValidatedEntry,
    wide: bool,
    signed: bool,
) -> bool {
    let signature_len = if signed { 4 } else { 0 };
    let field_start = match start.checked_add(signature_len) {
        Some(value) => value,
        None => return false,
    };
    if signed && !signature(bytes, start, DESCRIPTOR) {
        return false;
    }
    let width = if wide { 8 } else { 4 };
    let len = signature_len + 4 + width * 2;
    if start.checked_add(len) != Some(end) {
        return false;
    }
    let crc = match u32_at(bytes, field_start) {
        Ok(value) => value,
        Err(_) => return false,
    };
    let compressed_pos = field_start + 4;
    let uncompressed_pos = compressed_pos + width;
    let compressed = if wide {
        match u64_at(bytes, compressed_pos) {
            Ok(value) => value,
            Err(_) => return false,
        }
    } else {
        match u32_at(bytes, compressed_pos) {
            Ok(value) => value as u64,
            Err(_) => return false,
        }
    };
    let uncompressed = if wide {
        match u64_at(bytes, uncompressed_pos) {
            Ok(value) => value,
            Err(_) => return false,
        }
    } else {
        match u32_at(bytes, uncompressed_pos) {
            Ok(value) => value as u64,
            Err(_) => return false,
        }
    };
    crc == entry.crc32
        && compressed == entry.compressed_size
        && uncompressed == entry.uncompressed_size
}

fn signature(bytes: &[u8], pos: usize, expected: &[u8; 4]) -> bool {
    bytes.get(pos..pos.saturating_add(4)) == Some(expected)
}

fn u16_at(bytes: &[u8], pos: usize) -> Result<u16, Error> {
    let end = pos.checked_add(2).ok_or(Error::NotZip)?;
    let bytes = bytes.get(pos..end).ok_or(Error::NotZip)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(bytes: &[u8], pos: usize) -> Result<u32, Error> {
    let end = pos.checked_add(4).ok_or(Error::NotZip)?;
    let bytes = bytes.get(pos..end).ok_or(Error::NotZip)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn u64_at(bytes: &[u8], pos: usize) -> Result<u64, Error> {
    let end = pos.checked_add(8).ok_or(Error::NotZip)?;
    let bytes = bytes.get(pos..end).ok_or(Error::NotZip)?;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}
