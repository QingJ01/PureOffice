//! BIFF8 worksheet protection records. XLS has no XML-style per-operation
//! permission list: PROTECT/PASSWORD carry content protection and the hash,
//! OBJECTPROTECT and SCENPROTECT the two object-level switches.

use crate::protection::SheetProtection;
use crate::{Error, Workbook};
use pureoffice_opc::cfb_read::Cfb;

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).unwrap_or(0)
}

fn records(mut b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = vec![];
    while b.len() >= 4 {
        let (id, len) = (u16_at(b, 0), u16_at(b, 2) as usize);
        b = &b[4..];
        if b.len() < len {
            break;
        }
        out.push((id, &b[..len]));
        b = &b[len..];
    }
    out
}

fn sheet_offsets(globals: &[u8]) -> Vec<u32> {
    let mut out = vec![];
    for (id, data) in records(globals) {
        match id {
            0x0085 => out.push(u32_at(data, 0)),
            0x000A => break,
            _ => {}
        }
    }
    out
}

fn parse_sheet(records: &[(u16, &[u8])]) -> Option<SheetProtection> {
    let mut protection = SheetProtection::default();
    protection.options.objects = true;
    protection.options.scenarios = true;
    let mut seen = false;
    for (id, data) in records {
        match *id {
            0x0012 => {
                protection.enabled = u16_at(data, 0) != 0;
                seen = true;
            }
            0x0013 => {
                protection.legacy_password = Some(u16_at(data, 0));
                seen = true;
            }
            0x0063 => protection.options.objects = u16_at(data, 0) == 0,
            0x00DD => protection.options.scenarios = u16_at(data, 0) == 0,
            0x000A => break,
            _ => {}
        }
    }
    seen.then_some(protection)
}

/// Read each BIFF8 sheet substream's protection records by workbook-order
/// sheet name.
pub fn read(w: &mut Workbook, bytes: &[u8]) -> Result<(), Error> {
    let Some(c) = Cfb::open(bytes) else { return Ok(()) };
    let Some(stream) = c.stream("Workbook").or_else(|| c.stream("Book")) else { return Ok(()) };
    let offsets = sheet_offsets(&stream);
    let names = w.sheet_names();
    for (index, offset) in offsets.iter().take(names.len()).enumerate() {
        let Some(slice) = stream.get(*offset as usize..) else { continue };
        let sheet_records = records(slice);
        if let Some(protection) = parse_sheet(&sheet_records) {
            w.protection.insert(names[index].clone(), protection);
        }
    }
    Ok(())
}

/// Records inserted directly after a worksheet BOF on export.
pub fn export_records(protection: &SheetProtection, out: &mut Vec<u8>, rec: impl Fn(&mut Vec<u8>, u16, &[u8])) {
    if !protection.active() && protection.legacy_password.is_none() {
        return;
    }
    rec(out, 0x0012, &(u16::from(protection.active())).to_le_bytes());
    if let Some(hash) = protection.legacy_password {
        rec(out, 0x0013, &hash.to_le_bytes());
    }
    rec(out, 0x0063, &(u16::from(!protection.options.objects)).to_le_bytes());
    rec(out, 0x00DD, &(u16::from(!protection.options.scenarios)).to_le_bytes());
}

