//! task-40 scratch tool: dump a .doc's streams + FIB fc/lcb pairs so the
//! reader/writer can be mirrored against textutil-produced ground truth.
//! Usage: doc-dump <file.doc> [pair ...]

fn u16at(b: &[u8], o: usize) -> u16 { u16::from_le_bytes([b[o], b[o + 1]]) }
fn u32at(b: &[u8], o: usize) -> u32 { u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&a[1]).unwrap();
    let cfb = pureoffice_opc::cfb_read::Cfb::open(&bytes).unwrap();
    println!("streams: {:?}", cfb.names().collect::<Vec<_>>());
    let word = cfb.stream("WordDocument").unwrap();
    let flags = u16at(&word, 0x0A);
    let tname = if flags & 0x0200 != 0 { "1Table" } else { "0Table" };
    println!("flags={flags:#x} table={tname} fcMin={:#x} fcMac={:#x}", u32at(&word, 24), u32at(&word, 28));
    let table = cfb.stream(tname).unwrap_or_default();
    let data = cfb.stream("Data").unwrap_or_default();
    println!("table={}B data={}B", table.len(), data.len());
    let csw = u16at(&word, 32) as usize;
    let lw = 34 + csw * 2;
    let cslw = u16at(&word, lw) as usize;
    println!("ccpText={} ccpFtn={} ccpHdr={} ccpAtn={}", u32at(&word, lw + 2 + 3 * 4), u32at(&word, lw + 2 + 4 * 4), u32at(&word, lw + 2 + 5 * 4), u32at(&word, lw + 2 + 7 * 4));
    let fcl = lw + 2 + cslw * 4;
    let count = u16at(&word, fcl) as usize;
    let names = ["StshfOrig", "Stshf", "PlcffndRef", "PlcffndTxt", "PlcfandRef", "PlcfandTxt", "PlcfSed", "PlcPad", "PlcfPhe", "SttbfGlsy", "PlcfGlsy", "PlcfHdd", "PlcfBteChpx", "PlcfBtePapx", "PlcfSea", "SttbfFfn", "PlcfFldMom", "PlcfFldHdr", "PlcfFldFtn", "PlcfFldAtn", "PlcfFldMcr", "SttbfBkmk", "PlcfBkf", "PlcfBkl", "Cmds", "Unused1", "SttbfMcr", "PrDrvr", "PrEnvPort", "PrEnvLand", "Wss", "Dop", "SttbfAssoc", "Clx", "PlcfPgdFtn", "AutosaveSource", "GrpXstAtnOwners", "SttbfAtnbkmk", "Unused2", "Unused3", "PlcSpaMom", "PlcSpaHdr", "PlcfAtnbkf", "PlcfAtnbkl", "Pms", "FormFldSttbs", "PlcfendRef", "PlcfendTxt", "PlcfFldEdn", "PlcfPgdEdn", "DggInfo", "SttbfRMark", "SttbfCaption", "SttbfAutoCaption", "PlcfWkb", "PlcfSpl", "PlcftxbxTxt", "PlcffldTxbx", "PlcfHdrtxbxTxt", "PlcffldHdrTxbx", "StwUser", "SttbTtmbd", "CookieData", "PgdMotherOldOld", "BkdMotherOldOld", "PgdFtnOldOld", "BkdFtnOldOld", "PgdEdnOldOld", "BkdEdnOldOld", "SttbfIntlFld", "RouteSlip", "SttbSavedBy", "SttbFnm", "PlfLst", "PlfLfo", "PlcfTxbxBkd", "PlcfTxbxHdrBkd", "DocUndoWord9", "Rgbuse", "Usp", "Uskf", "PlcupcRgbuse", "PlcupcUsp", "SttbGlsyStyle", "Plgosl", "Plcocx", "PlcfBteLvc", "Modified", "Plcflvc", "Plcasumy", "Plcfgram", "SttbListNames", "SttbfUssr"];
    let pairs = fcl + 2;
    for i in 0..count.min(names.len()) {
        let f = u32at(&word, pairs + i * 8) as usize;
        let l = u32at(&word, pairs + i * 8 + 4) as usize;
        if l > 0 {
            println!("  [{i}] {:<20} fc={f:6} lcb={l:5}", names[i]);
        }
    }
    // Hex windows requested as extra args: "table:off:len" / "word:off:len" / "data:off:len".
    for arg in &a[2..] {
        let mut it = arg.split(':');
        let (s, off, len) = (it.next().unwrap_or(""), it.next().and_then(|s| s.parse().ok()).unwrap_or(0), it.next().and_then(|s| s.parse().ok()).unwrap_or(64));
        let b = match s { "table" => &table, "word" => &word, "data" => &data, _ => &bytes };
        let end = (off + len).min(b.len());
        println!("-- {s}[{off}..{end}]");
        for row in (off..end).step_by(16) {
            let r = (end - row).min(16);
            let hex: Vec<String> = b[row..row + r].iter().map(|b| format!("{b:02x}")).collect();
            let txt: String = b[row..row + r].iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
            println!("  {row:6}: {:<48} {txt}", hex.join(" "));
        }
    }
}
