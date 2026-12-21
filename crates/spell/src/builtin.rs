//! The built-in English word list, for when no system checker answers
//! (other platforms, tests, a background thread).
//!
//! Source: Webster's Second New International Dictionary (1934, public
//! domain; `/usr/share/dict/web2` on BSD and macOS) plus
//! `data/supplement.txt` (contractions, modern words, place names, written
//! for PureOffice), with typo-masking entries removed. `examples/gen_dict.rs`
//! front-codes and deflates it into `data/en.dict.z`; a word's rank is how
//! common it is in the macOS manual pages (counts only, no text kept) and
//! only orders suggestions.
//!
//! Inflections are not listed: [`Builtin::check`] derives them with plain
//! English suffix rules (cats, carried, stopped, making, happier, quickly)
//! and also takes British spellings of listed American ones (colour,
//! realise, centre, defence).

use crate::distance::{self, Scratch};
use std::cmp::Ordering;
use std::io::Read;
use std::sync::OnceLock;

static DATA: &[u8] = include_bytes!("../data/en.dict.z");

/// First line of the decompressed list.
pub const HEADER: &str = "pureoffice-spell 1";
/// Highest rank stored; unranked words count as rarer than all of them.
pub const MAX_RANK: u16 = 20000;

/// Misspellings the suffix rules would otherwise build from real words.
const NEVER: &[&str] = &[
    "occured", "occuring", "refered", "refering", "prefered", "prefering", "begining", "writting", "transfered", "transfering",
    "submited", "commited", "commiting", "permited", "admited", "omited", "regreted", "forgeting", "controled", "controling",
    "equiped", "truely", "wholely", "arguement", "basicly", "publically", "accidently", "untill", "runing", "stoped", "shoping",
    "swiming", "thier",
];

#[derive(Clone, Copy)]
struct Entry { start: u32, len: u8, chars: u8, rank: u16 }

pub struct Builtin {
    text: String,
    /// `text` with ASCII letters lower-cased (same offsets), for the suggestion scan.
    lower: String,
    entries: Vec<Entry>,
}

/// Letter case of a typed word: checked against how a dictionary entry is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape { Lower, Title, Upper, Mixed }

impl Shape {
    pub fn of(w: &str) -> Shape {
        let mut letters = w.chars().filter(|c| c.is_alphabetic());
        let Some(first) = letters.next() else { return Shape::Lower };
        let (mut up, mut low) = (0, 0);
        for c in letters { if c.is_uppercase() { up += 1 } else if c.is_lowercase() { low += 1 } }
        match (first.is_uppercase(), up, low) {
            (false, 0, _) => Shape::Lower,
            (true, 0, _) => Shape::Title,
            (true, _, 0) => Shape::Upper,
            _ => Shape::Mixed,
        }
    }
    /// `word` (written lower case) cased like this shape.
    pub fn apply(self, word: &str) -> String {
        match self {
            Shape::Upper => word.to_uppercase(),
            Shape::Title => { let mut c = word.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() }
            _ => word.to_string(),
        }
    }
}

/// Lower-case order, the order of the list (ties by bytes).
pub fn cmp_key(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase)).then_with(|| a.cmp(b))
}

fn cmp_lower(entry: &str, lower: &str) -> Ordering { entry.chars().flat_map(char::to_lowercase).cmp(lower.chars()) }

/// Whether dictionary `entry` allows `word` as typed: exactly, all in
/// capitals, or capitalised when the entry is lower case (the → The, THE;
/// Paris → PARIS but not paris).
pub fn accepts(entry: &str, word: &str) -> bool {
    if entry == word { return true }
    match Shape::of(entry) {
        Shape::Lower => matches!(Shape::of(word), Shape::Title | Shape::Upper) && word.to_lowercase() == entry,
        _ => Shape::of(word) == Shape::Upper && word == entry.to_uppercase(),
    }
}

/// Typed text as the list spells it: one apostrophe, no soft hyphens or
/// zero-width characters, ligatures as letters.
pub fn normalize(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        match c {
            '\u{2019}' | '\u{2018}' | '\u{2BC}' => out.push('\''),
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
            c if crate::words::is_invisible(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Accents removed (café → cafe, naïve → naive): the list is plain ASCII.
pub fn fold(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        let up = c.is_uppercase();
        let base = match c.to_lowercase().next().unwrap_or(c) {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
            'ď' | 'đ' => "d",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
            'ñ' | 'ń' | 'ņ' | 'ň' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
            'ŕ' | 'ř' => "r",
            'ś' | 'ŝ' | 'ş' | 'š' => "s",
            'ţ' | 'ť' => "t",
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
            'ý' | 'ÿ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            'ß' => "ss",
            'æ' => "ae",
            'œ' => "oe",
            m if crate::words::is_mark(m) => "",
            _ => { out.push(c); continue }
        };
        if up { out.push_str(&base.to_uppercase()) } else { out.push_str(base) }
    }
    out
}

impl Builtin {
    /// The embedded list, decoded on first use (a few tens of milliseconds).
    pub fn get() -> &'static Builtin {
        static LIST: OnceLock<Builtin> = OnceLock::new();
        LIST.get_or_init(|| Builtin::decode(DATA).expect("built-in word list"))
    }

    /// Read a list written by `examples/gen_dict.rs`.
    pub fn decode(z: &[u8]) -> Result<Builtin, String> {
        let mut raw = String::new();
        flate2::read::ZlibDecoder::new(z).read_to_string(&mut raw).map_err(|e| e.to_string())?;
        let mut lines = raw.lines();
        if lines.next() != Some(HEADER) { return Err("not a PureOffice word list".into()) }
        let (mut text, mut entries, mut prev) = (String::with_capacity(raw.len() * 2), vec![], String::new());
        for line in lines {
            let mut cs = line.chars();
            let keep = cs.next().ok_or("empty line")? as usize - '0' as usize;
            let (rest, rank) = match cs.as_str().split_once('\t') { Some((w, r)) => (w, r.parse().map_err(|_| "bad rank")?), None => (cs.as_str(), 0) };
            let keep = prev.char_indices().nth(keep).map_or(prev.len(), |(i, _)| i);
            prev.truncate(keep);
            prev.push_str(rest);
            if prev.len() > 255 { return Err("word too long".into()) }
            entries.push(Entry { start: text.len() as u32, len: prev.len() as u8, chars: prev.chars().count() as u8, rank });
            text.push_str(&prev);
        }
        Ok(Builtin { lower: text.to_ascii_lowercase(), text, entries })
    }

    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }

    fn word(&self, e: &Entry) -> &str { &self.text[e.start as usize..e.start as usize + e.len as usize] }

    /// Entries that are `lower` ignoring case (polish, Polish).
    fn find(&self, lower: &str) -> &[Entry] {
        let a = self.entries.partition_point(|e| cmp_lower(self.word(e), lower) == Ordering::Less);
        let b = a + self.entries[a..].partition_point(|e| cmp_lower(self.word(e), lower) == Ordering::Equal);
        &self.entries[a..b]
    }

    /// Listed as typed (with the case rules of [`accepts`]); no suffix rules.
    pub fn contains(&self, word: &str) -> bool {
        self.find(&word.to_lowercase()).iter().any(|e| accepts(self.word(e), word))
    }

    /// The frequency rank of `word` (1 = most common), 0 when unranked or unknown.
    pub fn rank(&self, word: &str) -> u16 {
        self.find(&word.to_lowercase()).iter().map(|e| e.rank).filter(|r| *r > 0).min().unwrap_or(0)
    }

    /// Whether `word` is spelled right: listed, an inflection or British
    /// spelling of a listed word, a possessive, or listed without accents.
    pub fn check(&self, word: &str) -> bool {
        let w = normalize(word);
        if self.known(&w) { return true }
        if let Some(base) = w.strip_suffix("'s").or_else(|| w.strip_suffix("'S")) && !base.is_empty() && self.known(base) { return true }
        let plain = fold(&w);
        plain != w && self.known(&plain)
    }

    fn known(&self, w: &str) -> bool {
        if self.contains(w) { return true }
        let shape = Shape::of(w);
        if shape == Shape::Mixed { return false }
        let lower = w.to_lowercase();
        if NEVER.contains(&lower.as_str()) { return false }
        variants(&lower).iter().any(|v| (v != &lower && self.base(v, shape)) || self.derived(v, shape, 0))
    }

    /// `lower` is a listed word a typed word of `shape` may be built on:
    /// proper nouns only for capitalised words (Parisians, not parisians).
    fn base(&self, lower: &str, shape: Shape) -> bool {
        self.find(lower).iter().any(|e| match Shape::of(self.word(e)) {
            Shape::Lower => true,
            Shape::Title => shape != Shape::Lower,
            _ => shape == Shape::Upper,
        })
    }

    /// An inflection of a listed word; a plural may be of a derived noun
    /// (developments, feelings, kindnesses), nothing deeper.
    fn derived(&self, w: &str, shape: Shape, depth: u8) -> bool {
        stems(w).iter().any(|(s, kind)| (depth == 0 || *kind == Kind::Noun) && (self.base(s, shape) || (*kind == Kind::Plural && depth == 0 && self.derived(s, shape, 1))))
    }

    /// Up to `max` corrections, best first, cased like `word`.
    pub fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        let w = normalize(word);
        let shape = Shape::of(&w);
        let low = w.to_lowercase();
        let chars: Vec<char> = low.chars().collect();
        let n = chars.len();
        if n == 0 || n > 40 || max == 0 { return vec![] }
        let limit = if n <= 2 { 1. } else if n <= 4 { 1.6 } else { 2. };
        let reach = limit as usize;
        let (mut scratch, mut buf, mut found) = (Scratch::default(), Vec::<char>::with_capacity(48), Vec::<(f32, String)>::new());
        for e in &self.entries {
            if (e.chars as usize).abs_diff(n) > reach { continue }
            let at = e.start as usize..e.start as usize + e.len as usize;
            // ASCII words compare as bytes of the lower-cased copy: no decoding per word.
            let d = if low.is_ascii() && e.chars == e.len {
                distance::distance(low.as_bytes(), &self.lower.as_bytes()[at.clone()], limit, &mut scratch)
            } else {
                buf.clear();
                buf.extend(self.text[at.clone()].chars().flat_map(char::to_lowercase));
                distance::distance(&chars, &buf, limit, &mut scratch)
            };
            let Some(d) = d else { continue };
            let word = &self.text[at];
            if word == w { continue }
            let mut score = d + rank_cost(e.rank);
            if word.chars().flat_map(char::to_lowercase).next() != chars.first().copied() { score += 0.3 }
            let proper = Shape::of(word) != Shape::Lower;
            if proper && shape == Shape::Lower && d > 0. { score += 0.2 }
            found.push((score, if proper || shape == Shape::Mixed { word.to_string() } else { shape.apply(word) }));
        }
        for (score, f) in self.inflected(&low, &chars, limit, &mut scratch) { found.push((score, shape.apply(&f))) }
        for (score, f) in self.moved(&chars) { found.push((score, shape.apply(&f))) }
        // Two words run together: alot → a lot, thankyou → thank you.
        for (k, _) in low.char_indices().skip(1) {
            let (a, b) = (&low[..k], &low[k..]);
            if let (Some(ra), Some(rb)) = (self.common(a), self.common(b)) {
                let a = if a == "i" { "I" } else { a };
                found.push((1. + rank_cost(ra).max(rank_cost(rb)), shape.apply(&format!("{a} {b}"))));
            }
        }
        found.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.cmp(&y.1)));
        let best = found.first().map_or(0., |x| x.0);
        let (mut out, mut seen) = (Vec::<String>::new(), std::collections::HashSet::new());
        for (score, s) in found {
            if score > best + 1.2 || out.len() == max { break }
            if seen.insert(s.to_lowercase()) { out.push(s) }
        }
        out
    }

    /// The rank of `s` as half of a split suggestion: a ranked lower-case
    /// word, among the 3000 commonest when shorter than four letters (no
    /// bare suffix), or a / I.
    fn common(&self, s: &str) -> Option<u16> {
        if s.chars().count() < 2 && s != "a" && s != "i" || ["ing", "ed", "er", "est", "es", "ly", "ment", "ness", "tion"].contains(&s) { return None }
        let short = s.chars().count() < 4;
        self.find(s).iter().filter(|e| e.rank > 0 && (!short || e.rank <= 3000) && (Shape::of(self.word(e)) == Shape::Lower || s == "i")).map(|e| e.rank).min()
    }

    /// Listed words with one letter of the typo moved two or three places
    /// (the distance counts that as two edits): tounge → tongue.
    fn moved(&self, chars: &[char]) -> Vec<(f32, String)> {
        let mut out = vec![];
        for i in 0..chars.len() {
            for j in (i.saturating_sub(3)..=(i + 3).min(chars.len() - 1)).filter(|j| j.abs_diff(i) >= 2) {
                let mut v = chars.to_vec();
                let c = v.remove(i);
                v.insert(j, c);
                let s: String = v.into_iter().collect();
                if self.contains(&s) { out.push((distance::MOVE + rank_cost(self.rank(&s)), s)) }
            }
        }
        out
    }

    /// Inflections of words near the typo's stem, which the list does not
    /// hold: occured → occurred, begining → beginning, writting → writing.
    fn inflected(&self, low: &str, chars: &[char], limit: f32, scratch: &mut Scratch) -> Vec<(f32, String)> {
        let mut out = vec![];
        for suf in ["s", "es", "ed", "d", "ing", "er", "est", "ly"] {
            let Some(t) = low.strip_suffix(suf) else { continue };
            let tc: Vec<char> = t.chars().collect();
            if tc.len() < 2 { continue }
            let mut bases = vec![t.to_string(), format!("{t}e")];
            if tc.len() >= 3 && tc[tc.len() - 1] == tc[tc.len() - 2] { bases.push(tc[..tc.len() - 1].iter().collect()) }
            if let Some(x) = t.strip_suffix('i') { bases.push(format!("{x}y")) }
            for c in bases {
                if !self.contains(&c) { continue }
                let last = c.chars().last().unwrap_or('e');
                let mut forms = vec![format!("{c}{suf}"), format!("{c}{last}{suf}")];
                if let Some(x) = c.strip_suffix('e') { forms.push(format!("{x}{suf}")) }
                if let Some(x) = c.strip_suffix('y') { forms.push(format!("{x}i{suf}")) }
                if suf == "s" { forms.push(format!("{c}es")) }
                for f in forms {
                    if f == low || !self.check(&f) { continue }
                    let fc: Vec<char> = f.chars().collect();
                    if let Some(d) = distance::distance(chars, &fc, limit, scratch) { out.push((d + rank_cost(self.rank(&c)), f)) }
                }
            }
        }
        out
    }
}

/// How much rarer words sink: up to 0.45 for ranked words, 0.6 unranked.
fn rank_cost(rank: u16) -> f32 {
    if rank == 0 { return 0.6 }
    0.45 * ((rank as f32).ln() / (MAX_RANK as f32).ln()).clamp(0., 1.)
}

/// British spellings tried as their American forms: colour → color,
/// realise → realize, analyse → analyze, centre → center, defence → defense.
fn variants(w: &str) -> Vec<String> {
    let mut out = vec![w.to_string()];
    if w.len() >= 5 && let Some(i) = w.rfind("our") && i > 0 && !crate::distance::is_vowel(w[..i].chars().last().unwrap_or('a')) {
        out.push(format!("{}or{}", &w[..i], &w[i + 3..]));
    }
    for (from, to) in [("isa", "iza"), ("ise", "ize"), ("isi", "izi"), ("yse", "yze"), ("ysi", "yzi")] {
        if let Some(i) = w.rfind(from) && i >= 3 { out.push(format!("{}{to}{}", &w[..i], &w[i + 3..])) }
    }
    for (from, to) in [("tre", "ter"), ("tres", "ters"), ("ence", "ense"), ("ences", "enses")] {
        if let Some(s) = w.strip_suffix(from) && s.len() >= 2 { out.push(format!("{s}{to}")) }
    }
    out
}

fn ends_sibilant(s: &str) -> bool { ["s", "x", "z", "ch", "sh"].iter().any(|e| s.ends_with(e)) }

fn is_consonant(c: char) -> bool { c.is_ascii_lowercase() && !distance::is_vowel(c) }

fn ends_consonant_y(s: &str) -> bool {
    let mut it = s.chars().rev();
    it.next() == Some('y') && it.next().is_some_and(is_consonant)
}

/// stop, run, big: one vowel between consonants, one syllable; these double
/// their last letter before -ed / -ing / -er (stopped, never stoped).
fn short_cvc(cs: &[char]) -> bool {
    let n = cs.len();
    if n < 3 || !is_consonant(cs[n - 1]) || matches!(cs[n - 1], 'w' | 'x' | 'y') || !distance::is_vowel(cs[n - 2]) || !is_consonant(cs[n - 3]) { return false }
    let mut groups = 0;
    let mut prev = false;
    for &c in cs { let v = distance::is_vowel(c); if v && !prev { groups += 1 } prev = v; }
    groups == 1
}

/// How a stem was found: a plural / third person (cats), a noun that can
/// itself take a plural (building, kindness), anything else.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind { Plural, Noun, Other }

/// Words `w` may be an inflection of.
fn stems(w: &str) -> Vec<(String, Kind)> {
    let mut out: Vec<(String, Kind)> = vec![];
    let long = |s: &str| s.chars().count() >= 2;
    if let Some(s) = w.strip_suffix("ies") && long(s) { out.push((format!("{s}y"), Kind::Plural)) }
    if let Some(s) = w.strip_suffix("es") && (ends_sibilant(s) || s.ends_with('o')) && long(s) { out.push((s.into(), Kind::Plural)) }
    if let Some(s) = w.strip_suffix('s') && long(s) && !ends_sibilant(s) && !ends_consonant_y(s) && !s.ends_with('\'') { out.push((s.into(), Kind::Plural)) }
    for suf in ["ed", "ing", "er", "est"] {
        let Some(s) = w.strip_suffix(suf) else { continue };
        if !long(s) { continue }
        let ing = suf == "ing";
        let kind = if ing || suf == "er" { Kind::Noun } else { Kind::Other };
        out.push((format!("{s}e"), kind));
        if !ing && let Some(t) = s.strip_suffix('i') { out.push((format!("{t}y"), kind)) }
        if ing && let Some(t) = s.strip_suffix('y') { out.push((format!("{t}ie"), kind)) }
        let cs: Vec<char> = s.chars().collect();
        let n = cs.len();
        if n >= 3 && cs[n - 1] == cs[n - 2] && is_consonant(cs[n - 1]) && !matches!(cs[n - 1], 'w' | 'x' | 'y') && distance::is_vowel(cs[n - 3]) {
            out.push((cs[..n - 1].iter().collect(), kind));
        }
        let ends_e = s.ends_with('e') && !(ing && ["ee", "oe", "ye"].iter().any(|e| s.ends_with(e)));
        if !ends_e && (ing || !ends_consonant_y(s)) && !short_cvc(&cs) { out.push((s.into(), kind)) }
    }
    if let Some(s) = w.strip_suffix("ly") && s.chars().count() >= 3 {
        if !s.ends_with('l') || w.ends_with("lly") { out.push((s.into(), Kind::Other)) }
        if let Some(t) = s.strip_suffix('i') { out.push((format!("{t}y"), Kind::Other)) }
        if let Some(t) = w.strip_suffix("ally") { out.push((t.into(), Kind::Other)) }
        if s.ends_with(|c: char| is_consonant(c) && c != 'l') { out.push((format!("{s}le"), Kind::Other)) }
        if w.ends_with("lly") { out.push((w[..w.len() - 1].into(), Kind::Other)) }
    }
    for suf in ["ness", "ment", "ful", "less", "ship", "hood"] {
        if let Some(s) = w.strip_suffix(suf) && s.chars().count() >= 3 {
            let kind = if suf == "ful" || suf == "less" { Kind::Other } else { Kind::Noun };
            out.push((s.into(), kind));
            if let Some(t) = s.strip_suffix('i') { out.push((format!("{t}y"), kind)) }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b() -> &'static Builtin { Builtin::get() }

    #[test]
    fn list_decodes_and_is_sorted() {
        let b = b();
        assert!(b.len() > 200_000, "{} words", b.len());
        assert!(b.entries.windows(2).all(|p| cmp_key(b.word(&p[0]), b.word(&p[1])) == Ordering::Less));
        assert!(b.rank("the") > 0 && b.rank("the") < 5);
        assert!(b.rank("the") < b.rank("receive") && b.rank("receive") > 0);
        assert!(Builtin::decode(b"not zlib").is_err());
    }

    #[test]
    fn plain_words_and_case() {
        let b = b();
        for w in ["the", "The", "THE", "receive", "definitely", "aardvark", "January", "JANUARY", "London", "email", "online", "don't", "Don’t", "I'm", "o'clock"] {
            assert!(b.check(w), "{w}");
        }
        for w in ["teh", "recieve", "definately", "seperate", "tHe", "london", "january", "i'm", "untill", "theyre", "doesnt", "qwzx"] {
            assert!(!b.check(w), "{w}");
        }
    }

    #[test]
    fn inflections_follow_suffix_rules() {
        let b = b();
        for w in ["cats", "boxes", "cities", "goes", "walked", "moved", "carried", "stopped", "running", "making", "seeing", "dying", "bigger", "happier", "happiest", "quickly", "happily", "possibly", "basically", "fully", "happiness", "developments", "Parisians", "emails", "downloaded"] {
            assert!(b.check(w), "{w}");
        }
        for w in ["catss", "boxs", "citys", "walkeds", "moveed", "carryed", "stoped", "runing", "makeing", "biger", "finaly", "occured", "truely", "parisians"] {
            assert!(!b.check(w), "{w}");
        }
    }

    #[test]
    fn possessives_accents_british_and_ligatures() {
        let b = b();
        for w in ["teacher's", "James's", "café", "naïve", "re\u{301}sume\u{301}", "colour", "favourite", "realise", "organisation", "analyse", "centre", "defence", "travelled", "o\u{FB03}ce"] {
            assert!(b.check(w), "{w}");
        }
        assert!(!b.check("teh's") && !b.check("cafè's's"));
    }

    #[test]
    fn suggestions_rank_likely_words_first() {
        let b = b();
        let first = |w: &str| b.suggest(w, 5).into_iter().next().unwrap_or_default();
        assert_eq!(first("teh"), "the");
        assert_eq!(first("recieve"), "receive");
        assert_eq!(first("definately"), "definitely");
        assert_eq!(first("seperate"), "separate");
        assert_eq!(first("untill"), "until");
        assert_eq!(first("accomodate"), "accommodate");
        assert_eq!(first("wierd"), "weird");
        assert_eq!(first("beleive"), "believe");
        assert!(b.suggest("tounge", 3).contains(&"tongue".to_string()), "{:?}", b.suggest("tounge", 5));
        assert!(b.suggest("alot", 5).contains(&"a lot".to_string()));
        assert_eq!(first("thankyou"), "thank you");
        assert!(!b.suggest("begining", 5).iter().any(|s| s.contains(' ')));
        assert_eq!(first("occured"), "occurred");
        assert_eq!(first("begining"), "beginning");
        assert_eq!(first("writting"), "writing");
        assert_eq!(first("Stoped"), "Stopped");
        assert_eq!(first("london"), "London");
        // Case follows the typed word.
        assert_eq!(first("Teh"), "The");
        assert_eq!(first("RECIEVE"), "RECEIVE");
        let s = b.suggest("thier", 8);
        assert!(s.len() <= 8 && s.contains(&"their".to_string()) && !s.contains(&"thier".to_string()));
        assert!(b.suggest("qqqqqqqqqqqqqq", 5).is_empty());
        assert!(b.suggest("", 5).is_empty() && b.suggest("teh", 0).is_empty());
    }

    #[test]
    fn shapes() {
        assert_eq!(Shape::of("word"), Shape::Lower);
        assert_eq!(Shape::of("Word"), Shape::Title);
        assert_eq!(Shape::of("WORD"), Shape::Upper);
        assert_eq!(Shape::of("wOrd"), Shape::Mixed);
        assert_eq!(Shape::of("iPhone"), Shape::Mixed);
        assert!(accepts("Paris", "PARIS") && !accepts("Paris", "paris") && accepts("the", "The") && !accepts("iPhone", "Iphone"));
        assert_eq!(fold("Ångström"), "Angstrom");
        assert_eq!(normalize("don’t\u{AD}"), "don't");
    }
}
