//! A tolerant reader for Compound File Binary containers ([MS-CFB]): the
//! .doc / .xls / .ppt / .wps family and encrypted OOXML. Files in the wild
//! (and some converters' output) break rules a strict reader enforces, such
//! as MiniFAT entries reused or chains that run long; this reader follows
//! chains with loop guards and trusts the directory's stream sizes.

pub struct Cfb<'a> {
    data: &'a [u8],
    sector: usize,
    fat: Vec<u32>,
    minifat: Vec<u32>,
    ministream: Vec<u8>,
    cutoff: u64,
    /// (name, start sector, size) of every stream.
    entries: Vec<(String, u32, u64)>,
}

const END: u32 = 0xFFFF_FFFA;

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}

impl<'a> Cfb<'a> {
    pub fn open(data: &'a [u8]) -> Option<Cfb<'a>> {
        if !data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
            return None;
        }
        let shift = u16_at(data, 30);
        if !(7..=16).contains(&shift) {
            return None;
        }
        let sector = 1usize << shift;
        let mut c = Cfb { data, sector, fat: vec![], minifat: vec![], ministream: vec![], cutoff: u32_at(data, 56).max(1) as u64, entries: vec![] };
        // FAT sector ids: 109 in the header, then the DIFAT chain.
        let mut fat_ids: Vec<u32> = (0..109).map(|i| u32_at(data, 76 + i * 4)).filter(|&s| s < END).collect();
        let mut difat = u32_at(data, 68);
        let mut guard = 0;
        while difat < END && guard < 100_000 {
            let s = c.sector_bytes(difat)?;
            let per = sector / 4 - 1;
            fat_ids.extend((0..per).map(|i| u32_at(s, i * 4)).filter(|&s| s < END));
            difat = u32_at(s, per * 4);
            guard += 1;
        }
        for id in fat_ids {
            if let Some(s) = c.sector_bytes(id) {
                c.fat.extend((0..sector / 4).map(|i| u32_at(s, i * 4)));
            }
        }
        let dir = c.chain_bytes(u32_at(data, 48), u64::MAX);
        let mut root = (0u32, 0u64);
        for (i, e) in dir.as_chunks::<128>().0.iter().enumerate() {
            let n = (u16_at(e, 64) as usize).min(64);
            let name = String::from_utf16_lossy(&e[..n.saturating_sub(2)].as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p)).collect::<Vec<_>>());
            let (kind, start, size) = (e[66], u32_at(e, 116), u32_at(e, 120) as u64);
            if i == 0 || kind == 5 {
                root = (start, size);
            } else if kind == 2 {
                c.entries.push((name, start, size));
            }
        }
        let mf = c.chain_bytes(u32_at(data, 60), u64::MAX);
        c.minifat = mf.as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p)).collect();
        c.ministream = c.chain_bytes(root.0, root.1);
        Some(c)
    }

    fn sector_bytes(&self, id: u32) -> Option<&'a [u8]> {
        let off = (id as usize + 1) * self.sector;
        self.data.get(off..off + self.sector).or_else(|| self.data.get(off..))
    }

    fn chain_bytes(&self, start: u32, size: u64) -> Vec<u8> {
        let mut out = vec![];
        let mut s = start;
        let mut seen = std::collections::HashSet::new();
        while s < END && seen.insert(s) && (out.len() as u64) < size {
            match self.sector_bytes(s) {
                Some(b) => out.extend_from_slice(b),
                None => break,
            }
            s = self.fat.get(s as usize).copied().unwrap_or(END);
        }
        if size != u64::MAX {
            out.truncate(size as usize);
        }
        out
    }

    fn mini_bytes(&self, start: u32, size: u64) -> Vec<u8> {
        let mut out = vec![];
        let mut s = start;
        let mut seen = std::collections::HashSet::new();
        while s < END && seen.insert(s) && (out.len() as u64) < size {
            let off = s as usize * 64;
            match self.ministream.get(off..off + 64) {
                Some(b) => out.extend_from_slice(b),
                None => break,
            }
            s = self.minifat.get(s as usize).copied().unwrap_or(END);
        }
        out.truncate(size as usize);
        out
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.0.as_str())
    }

    pub fn has(&self, name: &str) -> bool {
        self.entries.iter().any(|e| e.0.eq_ignore_ascii_case(name))
    }

    /// A stream's bytes by name (the first match anywhere in the tree).
    pub fn stream(&self, name: &str) -> Option<Vec<u8>> {
        let (_, start, size) = self.entries.iter().find(|e| e.0.eq_ignore_ascii_case(name))?;
        Some(if *size < self.cutoff { self.mini_bytes(*start, *size) } else { self.chain_bytes(*start, *size) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_what_the_cfb_crate_writes() {
        let mut c = cfb::CompoundFile::create(std::io::Cursor::new(vec![])).unwrap();
        c.create_stream("/Small").unwrap().write_all(b"tiny stream").unwrap();
        let big: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        c.create_stream("/Big").unwrap().write_all(&big).unwrap();
        c.flush().unwrap();
        let bytes = c.into_inner().into_inner();
        let r = Cfb::open(&bytes).unwrap();
        assert_eq!(r.stream("Small").as_deref(), Some(&b"tiny stream"[..]));
        assert_eq!(r.stream("big"), Some(big));
        assert!(r.has("SMALL") && !r.has("Nope"));
    }
}
