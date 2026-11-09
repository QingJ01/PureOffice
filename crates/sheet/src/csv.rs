//! CSV / TSV: encoding and delimiter detection, RFC 4180 quoting, and the
//! value rules that keep identifiers intact (`001` stays `001`, an 18-digit
//! ID number is not turned into 1.23457E+17).

use encoding_rs::Encoding;

#[derive(Clone, Debug, PartialEq)]
pub struct TextFormat {
    /// `encoding_rs` name: UTF-8, GBK, gb18030, UTF-16LE …
    pub encoding: &'static str,
    pub bom: bool,
    pub delimiter: u8,
    pub crlf: bool,
}

impl TextFormat {
    pub fn default_for(tsv: bool) -> TextFormat {
        // Excel on Chinese Windows only reads UTF-8 csv correctly with a BOM.
        TextFormat { encoding: "UTF-8", bom: true, delimiter: if tsv { b'\t' } else { b',' }, crlf: true }
    }
}

/// Decode `bytes` and split them into rows.
pub fn read(bytes: &[u8], tsv: bool) -> (Vec<Vec<String>>, TextFormat) {
    let (text, encoding, bom) = decode(bytes);
    let crlf = text.contains("\r\n");
    let delimiter = if tsv { b'\t' } else { sniff_delimiter(&text) };
    (parse(&text, delimiter as char), TextFormat { encoding, bom, delimiter, crlf })
}

pub fn decode(bytes: &[u8]) -> (String, &'static str, bool) {
    if let Some((enc, n)) = Encoding::for_bom(bytes) {
        let (t, _) = enc.decode_without_bom_handling(&bytes[n..]);
        return (t.into_owned(), enc.name(), true);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), "UTF-8", false);
    }
    let mut d = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    d.feed(bytes, true);
    // A Chinese locale guess: GBK files are the common non-UTF-8 case.
    let enc = d.guess(Some(b"cn"), chardetng::Utf8Detection::Allow);
    // gb18030 is a superset of GBK and decodes every GBK file the same.
    let enc = if enc == encoding_rs::GBK { encoding_rs::GB18030 } else { enc };
    let (t, _) = enc.decode_without_bom_handling(bytes);
    (t.into_owned(), enc.name(), false)
}

/// The delimiter that splits the first lines into the most consistent
/// number of fields (comma, semicolon, tab, pipe).
fn sniff_delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(20).collect();
    let mut best = (b',', 0usize);
    for &d in b",;\t|" {
        let counts: Vec<usize> = lines.iter().map(|l| parse(l, d as char).first().map(|r| r.len()).unwrap_or(0)).collect();
        let Some(&first) = counts.first() else { continue };
        let consistent = counts.iter().filter(|&&n| n == first).count();
        let score = if first > 1 { consistent * first } else { 0 };
        if score > best.1 {
            best = (d, score);
        }
    }
    best.0
}

/// RFC 4180 rows: quoted fields may hold delimiters, `""` and line breaks.
pub fn parse(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let mut row = vec![];
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => quoted = true,
            c if c == delim => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

pub fn write(rows: &[Vec<String>], fmt: &TextFormat) -> Vec<u8> {
    let d = fmt.delimiter as char;
    let nl = if fmt.crlf { "\r\n" } else { "\n" };
    let mut s = String::new();
    for row in rows {
        let line: Vec<String> = row.iter().map(|f| if f.contains(d) || f.contains('"') || f.contains('\n') || f.contains('\r') { format!("\"{}\"", f.replace('"', "\"\"")) } else { f.clone() }).collect();
        s.push_str(&line.join(&d.to_string()));
        s.push_str(nl);
    }
    let enc = Encoding::for_label(fmt.encoding.as_bytes()).unwrap_or(encoding_rs::UTF_8);
    let mut out = vec![];
    if fmt.bom {
        match enc.name() {
            "UTF-8" => out.extend_from_slice(&[0xEF, 0xBB, 0xBF]),
            "UTF-16LE" => out.extend_from_slice(&[0xFF, 0xFE]),
            "UTF-16BE" => out.extend_from_slice(&[0xFE, 0xFF]),
            _ => {}
        }
    }
    match enc.name() {
        // encoding_rs only decodes UTF-16; encode it by hand.
        "UTF-16LE" => s.encode_utf16().for_each(|u| out.extend_from_slice(&u.to_le_bytes())),
        "UTF-16BE" => s.encode_utf16().for_each(|u| out.extend_from_slice(&u.to_be_bytes())),
        _ => out.extend_from_slice(&enc.encode(&s).0),
    }
    out
}

/// What to type into the cell for a csv field. Digit strings that a number
/// would mangle (leading zeros, more than 15 significant digits) and values
/// that look like formulas are entered as text with a quote prefix, the way
/// WPS asks before converting.
pub fn cell_input(v: &str) -> String {
    let t = v.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    let all_digits = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    if (all_digits && ((digits.len() > 1 && digits.starts_with('0')) || digits.len() > 15)) || t.starts_with('=') || t.starts_with('\'') {
        return format!("'{v}");
    }
    v.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_round_trip() {
        let rows = vec![vec!["a,b".to_string(), "say \"hi\"".into(), "two\nlines".into()], vec!["1".into(), "".into(), "x".into()]];
        let f = TextFormat::default_for(false);
        let bytes = write(&rows, &f);
        let (back, f2) = read(&bytes, false);
        assert_eq!(back, rows);
        assert!(f2.bom && f2.crlf);
    }

    #[test]
    fn gbk_and_delimiters() {
        let (gbk, _, _) = encoding_rs::GBK.encode("姓名;年龄\n张三;18\n李四;20\n");
        let (rows, f) = read(&gbk, false);
        assert_eq!(rows[1], vec!["张三", "18"]);
        assert_eq!(f.delimiter, b';');
        assert!(f.encoding.eq_ignore_ascii_case("gb18030"), "{}", f.encoding);
        let again = write(&rows, &f);
        assert_eq!(read(&again, false).0, rows);
    }

    #[test]
    fn identifiers_stay_text() {
        assert_eq!(cell_input("001"), "'001");
        assert_eq!(cell_input("110101199003071234"), "'110101199003071234");
        assert_eq!(cell_input("=1+1"), "'=1+1");
        assert_eq!(cell_input("12.5"), "12.5");
        assert_eq!(cell_input("0"), "0");
    }

    #[test]
    fn workbook_csv_round_trip() {
        let csv = "编号,名称,金额\r\n001,苹果,3.5\r\n002,香蕉,12\r\n";
        let w = crate::Workbook::open(csv.as_bytes(), pureoffice_opc::FileKind::Csv, "t").unwrap();
        assert_eq!(w.model.get_formatted_cell_value(0, 2, 1).unwrap(), "001");
        let out = w.save(pureoffice_opc::FileKind::Csv).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), csv);
    }
}
