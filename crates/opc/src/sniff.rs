//! What a file is, from its bytes. The extension is only a tie-breaker for
//! plain text (.md vs .csv vs .txt) and for WPS's own names of the binary
//! formats (.wps / .et / .dps share their structure with .doc / .xls / .ppt).

use std::io::Read;

/// Which component opens a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Writer,
    Sheet,
    Slides,
    Pdf,
    Markdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    Docx, Docm, Dotx, Dotm, Doc, Wps, Rtf, Odt, Html, Txt,
    Xlsx, Xlsm, Xltx, Xlsb, Xls, Et, Ods, Csv, Tsv,
    Pptx, Pptm, Potx, Ppsx, Ppt, Dps, Odp,
    Pdf,
    Markdown,
    /// An encrypted docx / xlsx / pptx (CFB wrapping `EncryptedPackage`):
    /// which one is only known after decryption.
    EncryptedOoxml,
    Unknown,
}

impl FileKind {
    pub fn family(self) -> Option<Family> {
        use FileKind::*;
        Some(match self {
            Docx | Docm | Dotx | Dotm | Doc | Wps | Rtf | Odt | Html | Txt => Family::Writer,
            Xlsx | Xlsm | Xltx | Xlsb | Xls | Et | Ods | Csv | Tsv => Family::Sheet,
            Pptx | Pptm | Potx | Ppsx | Ppt | Dps | Odp => Family::Slides,
            Pdf => Family::Pdf,
            Markdown => Family::Markdown,
            EncryptedOoxml | Unknown => return None,
        })
    }

    /// Formats saved back as themselves. The rest open in 兼容模式 and save
    /// as [`FileKind::modern`].
    pub fn writable(self) -> bool {
        use FileKind::*;
        matches!(self, Docx | Docm | Dotx | Dotm | Doc | Rtf | Html | Txt | Xlsx | Xlsm | Xltx | Xls | Csv | Tsv | Pptx | Pptm | Potx | Ppsx | Ppt | Pdf | Markdown)
    }

    /// The format a read-only kind is saved as.
    pub fn modern(self) -> FileKind {
        use FileKind::*;
        match self.family() {
            _ if self.writable() => self,
            Some(Family::Writer) => Docx,
            Some(Family::Sheet) => Xlsx,
            Some(Family::Slides) => Pptx,
            _ => self,
        }
    }

    /// Binary pre-2007 formats and their WPS twins: shown as 兼容模式.
    pub fn legacy(self) -> bool {
        use FileKind::*;
        matches!(self, Doc | Wps | Xls | Et | Ppt | Dps)
    }

    pub fn templ(self) -> bool {
        matches!(self, FileKind::Dotx | FileKind::Dotm | FileKind::Xltx | FileKind::Potx)
    }

    pub fn macros(self) -> bool {
        matches!(self, FileKind::Docm | FileKind::Dotm | FileKind::Xlsm | FileKind::Pptm)
    }

    pub fn ext(self) -> &'static str {
        use FileKind::*;
        match self {
            Docx => "docx", Docm => "docm", Dotx => "dotx", Dotm => "dotm", Doc => "doc", Wps => "wps", Rtf => "rtf", Odt => "odt", Html => "html", Txt => "txt",
            Xlsx => "xlsx", Xlsm => "xlsm", Xltx => "xltx", Xlsb => "xlsb", Xls => "xls", Et => "et", Ods => "ods", Csv => "csv", Tsv => "tsv",
            Pptx => "pptx", Pptm => "pptm", Potx => "potx", Ppsx => "ppsx", Ppt => "ppt", Dps => "dps", Odp => "odp",
            Pdf => "pdf", Markdown => "md", EncryptedOoxml | Unknown => "",
        }
    }

    pub fn from_ext(ext: &str) -> FileKind {
        use FileKind::*;
        match ext.to_ascii_lowercase().as_str() {
            "docx" => Docx, "docm" => Docm, "dotx" => Dotx, "dotm" => Dotm, "doc" | "dot" => Doc, "wps" | "wpt" => Wps, "rtf" => Rtf, "odt" => Odt, "html" | "htm" => Html, "txt" | "text" => Txt,
            "xlsx" => Xlsx, "xlsm" => Xlsm, "xltx" => Xltx, "xlsb" => Xlsb, "xls" | "xlt" => Xls, "et" | "ett" => Et, "ods" => Ods, "csv" => Csv, "tsv" | "tab" => Tsv,
            "pptx" => Pptx, "pptm" => Pptm, "potx" => Potx, "ppsx" => Ppsx, "ppt" | "pps" | "pot" => Ppt, "dps" | "dpt" => Dps, "odp" => Odp,
            "pdf" => Pdf, "md" | "markdown" | "mdown" | "mkd" => Markdown,
            _ => Unknown,
        }
    }

    /// Every extension the app registers with the OS, per family.
    pub fn all() -> &'static [FileKind] {
        use FileKind::*;
        &[Docx, Docm, Dotx, Dotm, Doc, Wps, Rtf, Odt, Txt, Xlsx, Xlsm, Xltx, Xlsb, Xls, Et, Ods, Csv, Tsv, Pptx, Pptm, Potx, Ppsx, Ppt, Dps, Odp, Pdf, Markdown]
    }
}

const CFB_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Identify `bytes`; `ext` (without the dot) breaks ties the bytes cannot.
pub fn sniff(bytes: &[u8], ext: &str) -> FileKind {
    let by_ext = FileKind::from_ext(ext);
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return zip_kind(bytes, by_ext);
    }
    if bytes.starts_with(&CFB_MAGIC) {
        return cfb_kind(bytes, by_ext);
    }
    let head = &bytes[..bytes.len().min(1024)];
    if find(head, b"%PDF-").is_some() {
        return FileKind::Pdf;
    }
    if head.starts_with(b"{\\rtf") {
        return FileKind::Rtf;
    }
    match by_ext {
        FileKind::Markdown | FileKind::Csv | FileKind::Tsv | FileKind::Txt | FileKind::Html => return by_ext,
        _ => {}
    }
    let lower = String::from_utf8_lossy(head).to_ascii_lowercase();
    let t = lower.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with("<!doctype html") || t.starts_with("<html") {
        return FileKind::Html;
    }
    // A mislabelled binary stays Unknown; anything else that decodes is text.
    if head.iter().filter(|&&b| b == 0).count() > head.len() / 16 && !utf16(head) {
        return FileKind::Unknown;
    }
    if by_ext == FileKind::Unknown { FileKind::Txt } else { by_ext }
}

fn utf16(b: &[u8]) -> bool {
    b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF])
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn zip_kind(bytes: &[u8], by_ext: FileKind) -> FileKind {
    let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else { return FileKind::Unknown };
    let mut read = |name: &str| -> Option<String> {
        let mut f = z.by_name(name).ok()?;
        let mut s = String::new();
        f.read_to_string(&mut s).ok()?;
        Some(s)
    };
    if let Some(m) = read("mimetype") {
        return match m.trim() {
            "application/vnd.oasis.opendocument.text" => FileKind::Odt,
            "application/vnd.oasis.opendocument.spreadsheet" => FileKind::Ods,
            "application/vnd.oasis.opendocument.presentation" => FileKind::Odp,
            _ => FileKind::Unknown,
        };
    }
    let Some(ct) = read("[Content_Types].xml") else { return FileKind::Unknown };
    use FileKind::*;
    // Main-part content types (ECMA-376 + the macro / binary variants).
    const MAIN: &[(&str, FileKind)] = &[
        ("wordprocessingml.document.main+xml", Docx),
        ("ms-word.document.macroEnabled.main+xml", Docm),
        ("wordprocessingml.template.main+xml", Dotx),
        ("ms-word.template.macroEnabledTemplate.main+xml", Dotm),
        ("spreadsheetml.sheet.main+xml", Xlsx),
        ("ms-excel.sheet.macroEnabled.main+xml", Xlsm),
        ("spreadsheetml.template.main+xml", Xltx),
        ("ms-excel.sheet.binary.macroEnabled.main", Xlsb),
        ("presentationml.presentation.main+xml", Pptx),
        ("ms-powerpoint.presentation.macroEnabled.main+xml", Pptm),
        ("presentationml.template.main+xml", Potx),
        ("presentationml.slideshow.main+xml", Ppsx),
    ];
    MAIN.iter().find(|(t, _)| ct.contains(t)).map(|(_, k)| *k).unwrap_or(match by_ext.family() {
        // A package whose main part type we don't know: trust the extension.
        Some(_) if by_ext != Pdf && by_ext != Markdown => by_ext,
        _ => Unknown,
    })
}

fn cfb_kind(bytes: &[u8], by_ext: FileKind) -> FileKind {
    let Some(c) = crate::cfb_read::Cfb::open(bytes) else { return FileKind::Unknown };
    let has = |n: &str| c.has(n);
    use FileKind::*;
    if has("EncryptedPackage") {
        return EncryptedOoxml;
    }
    // WPS writes the same streams as Office; only its extensions differ.
    if has("WordDocument") {
        return if by_ext == Wps { Wps } else { Doc };
    }
    if has("Workbook") || has("Book") {
        return if by_ext == Et { Et } else { Xls };
    }
    if has("PowerPoint Document") {
        return if by_ext == Dps { Dps } else { Ppt };
    }
    Unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Package;

    fn pkg(ct: &str) -> Vec<u8> {
        let mut p = Package::new();
        p.put("x/main.xml", "<a/>", Some(ct));
        p.write()
    }

    #[test]
    fn packages_by_main_part() {
        let w = "application/vnd.openxmlformats-officedocument.";
        assert_eq!(sniff(&pkg(&format!("{w}wordprocessingml.document.main+xml")), "bin"), FileKind::Docx);
        assert_eq!(sniff(&pkg(&format!("{w}spreadsheetml.sheet.main+xml")), "docx"), FileKind::Xlsx);
        assert_eq!(sniff(&pkg(&format!("{w}presentationml.slideshow.main+xml")), ""), FileKind::Ppsx);
        assert_eq!(sniff(&pkg("application/vnd.ms-excel.sheet.macroEnabled.main+xml"), "xlsx"), FileKind::Xlsm);
        assert_eq!(FileKind::Xlsm.family(), Some(Family::Sheet));
    }

    #[test]
    fn cfb_streams() {
        let mk = |stream: &str| {
            let mut c = cfb::CompoundFile::create(std::io::Cursor::new(vec![])).unwrap();
            c.create_stream(stream).unwrap();
            c.flush().unwrap();
            c.into_inner().into_inner()
        };
        assert_eq!(sniff(&mk("/WordDocument"), "doc"), FileKind::Doc);
        assert_eq!(sniff(&mk("/WordDocument"), "wps"), FileKind::Wps);
        assert_eq!(sniff(&mk("/Workbook"), "xlsx"), FileKind::Xls);
        assert_eq!(sniff(&mk("/PowerPoint Document"), "dps"), FileKind::Dps);
        assert_eq!(sniff(&mk("/EncryptedPackage"), "docx"), FileKind::EncryptedOoxml);
    }

    #[test]
    fn text_and_pdf() {
        assert_eq!(sniff(b"%PDF-1.7\n", "txt"), FileKind::Pdf);
        assert_eq!(sniff(b"{\\rtf1\\ansi}", "doc"), FileKind::Rtf);
        assert_eq!(sniff(b"# Title\n", "md"), FileKind::Markdown);
        assert_eq!(sniff(b"a,b\n1,2\n", "csv"), FileKind::Csv);
        assert_eq!(sniff(b"<!DOCTYPE html><p>x", "doc"), FileKind::Html);
        assert_eq!(sniff(b"plain", ""), FileKind::Txt);
        assert_eq!(sniff(&[0u8; 64], "docx"), FileKind::Unknown);
        assert_eq!(FileKind::Et.modern(), FileKind::Xlsx);
        assert_eq!(FileKind::Doc.modern(), FileKind::Doc);
        assert!(FileKind::Dps.legacy());
    }
}
