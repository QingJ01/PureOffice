//! Builds `data/en.dict.z`, the built-in word list (see `src/builtin.rs`):
//!
//! ```sh
//! cargo run --release -p pureoffice_spell --example gen_dict -- \
//!     /usr/share/dict/web2 /usr/share/man crates/spell/data/supplement.txt crates/spell/data/en.dict.z
//! ```
//!
//! Words: web2 (Webster's Second, public domain) minus its one-letter and
//! lower-case two-letter entries and the `-word` lines of the supplement,
//! plus the supplement's words. Ranks: how often each word occurs in the
//! corpus directory (macOS man pages were used), most frequent first, for
//! the top `MAX_RANK`; ranks only order suggestions. Output: a header line,
//! then one word per line in `cmp_key` order, front-coded (a char `'0' + n`
//! for the n chars shared with the previous word, then the rest, then a tab
//! and the rank if any), zlib-compressed.

use flate2::{Compression, write::ZlibEncoder};
use pureoffice_spell::{HEADER, MAX_RANK, cmp_key};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [web2, corpus, supplement, out] = &args[..] else {
        eprintln!("usage: gen_dict <web2> <corpus dir> <supplement.txt> <out.z>");
        std::process::exit(2)
    };
    let sup = std::fs::read_to_string(supplement).expect("read supplement");
    let (mut add, mut remove) = (vec![], HashSet::new());
    for tok in sup.lines().map(|l| l.split('#').next().unwrap_or("")).flat_map(str::split_whitespace) {
        match tok.strip_prefix('-') { Some(w) => { remove.insert(w.to_string()); } None => add.push(tok.to_string()) }
    }
    let mut words: Vec<String> = std::fs::read_to_string(web2).expect("read web2").lines().map(str::trim)
        .filter(|w| !w.is_empty() && !remove.contains(*w))
        .filter(|w| { let n = w.chars().count(); n > 2 || (n == 2 && !w.chars().all(|c| c.is_ascii_lowercase())) })
        .map(String::from).collect();
    words.extend(add.iter().cloned());
    words.sort_by(|a, b| cmp_key(a, b));
    words.dedup();

    let mut counts: HashMap<String, u64> = HashMap::new();
    walk(Path::new(corpus), &mut |text| count(text, &mut counts));
    let lower: HashSet<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let short: HashSet<String> = add.iter().filter(|w| w.chars().count() <= 2).map(|w| w.to_lowercase()).collect();
    let mut ranked: Vec<(&String, &u64)> = counts.iter().filter(|(w, c)| **c >= 3 && lower.contains(*w) && (w.len() >= 3 || short.contains(*w))).collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let rank: HashMap<&str, u16> = ranked.iter().take(MAX_RANK as usize).enumerate().map(|(i, (w, _))| (w.as_str(), i as u16 + 1)).collect();

    let mut text = format!("{HEADER}\n");
    let mut prev: Vec<char> = vec![];
    for w in &words {
        let cs: Vec<char> = w.chars().collect();
        let keep = prev.iter().zip(&cs).take_while(|(a, b)| a == b).count().min(74);
        text.push(char::from(b'0' + keep as u8));
        text.extend(&cs[keep..]);
        if let Some(r) = rank.get(w.to_lowercase().as_str()) { text.push_str(&format!("\t{r}")); }
        text.push('\n');
        prev = cs;
    }
    let mut z = ZlibEncoder::new(Vec::new(), Compression::best());
    z.write_all(text.as_bytes()).expect("compress");
    let bytes = z.finish().expect("compress");
    std::fs::write(out, &bytes).expect("write output");
    eprintln!("{} words, {} ranked, {} bytes", words.len(), rank.len(), bytes.len());
}

fn walk(dir: &Path, f: &mut dyn FnMut(&str)) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() { walk(&p, f); continue }
        let Ok(bytes) = std::fs::read(&p) else { continue };
        if bytes.len() > 4 << 20 { continue }
        let bytes = if p.extension().is_some_and(|e| e == "gz") {
            let mut out = vec![];
            if flate2::read::GzDecoder::new(&bytes[..]).read_to_end(&mut out).is_err() { continue }
            out
        } else { bytes };
        f(&String::from_utf8_lossy(&bytes));
    }
}

/// Counts plain and capitalised words of a man page, skipping troff
/// requests (`.SH`) and escapes (`\fB`, `\(em`, `\*(Tm`).
fn count(text: &str, counts: &mut HashMap<String, u64>) {
    let mut flush = |w: &mut String| {
        let mut cs = w.chars();
        if cs.next().is_some() && cs.all(|c| c.is_ascii_lowercase()) { *counts.entry(w.to_ascii_lowercase()).or_default() += 1 }
        w.clear();
    };
    for line in text.lines() {
        let line = if line.starts_with(['.', '\'']) { line.split_once(char::is_whitespace).map_or("", |x| x.1) } else { line };
        let (mut word, mut chars) = (String::new(), line.chars());
        while let Some(c) = chars.next() {
            if c == '\\' {
                flush(&mut word);
                match chars.next() {
                    Some('f' | '*' | 'n') => { if chars.next() == Some('(') { chars.next(); chars.next(); } }
                    Some('(') => { chars.next(); chars.next(); }
                    _ => {}
                }
            } else if c.is_ascii_alphabetic() {
                word.push(c);
            } else {
                flush(&mut word);
            }
        }
        flush(&mut word);
    }
}
