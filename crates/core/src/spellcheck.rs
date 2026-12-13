//! Writer spellchecking on the bundled Hunspell `en_US` dictionary.
//!
//! The UI owns token placement and persistence; this module is the pure,
//! testable part: scan rich text into misspelled byte ranges, check one word
//! against the dictionary plus the user's words, and suggest corrections.

use crate::model::{RichText, TrackKind};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;
use unicode_normalization::char::is_combining_mark;
use unicode_script::{Script, UnicodeScript};

static ENGLISH: LazyLock<spellbook::Dictionary> = LazyLock::new(|| {
    spellbook::Dictionary::new(include_str!("../dict/en_US.aff"), include_str!("../dict/en_US.dic")).expect("bundled en_US dictionary must parse")
});
static FRENCH: LazyLock<spellbook::Dictionary> = LazyLock::new(|| {
    spellbook::Dictionary::new(include_str!("../dict/fr.aff"), include_str!("../dict/fr.dic")).expect("bundled French dictionary must parse")
});
static GERMAN: LazyLock<spellbook::Dictionary> = LazyLock::new(|| {
    spellbook::Dictionary::new(include_str!("../dict/de.aff"), include_str!("../dict/de.dic")).expect("bundled German dictionary must parse")
});
static SPANISH: LazyLock<spellbook::Dictionary> = LazyLock::new(|| {
    spellbook::Dictionary::new(include_str!("../dict/es.aff"), include_str!("../dict/es.dic")).expect("bundled Spanish dictionary must parse")
});

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all="lowercase")]
pub enum SpellLanguage {
    /// No document language metadata exists yet, so auto means the supported union.
    #[default]
    Auto,
    English,
    French,
    German,
    Spanish,
}

impl SpellLanguage {
    pub const ALL: [SpellLanguage; 5] = [SpellLanguage::Auto, SpellLanguage::English, SpellLanguage::French, SpellLanguage::German, SpellLanguage::Spanish];
}

fn dictionary_check(language: SpellLanguage, word: &str) -> bool {
    match language {
        SpellLanguage::Auto => ENGLISH.check(word) || FRENCH.check(word) || GERMAN.check(word) || SPANISH.check(word),
        SpellLanguage::English => ENGLISH.check(word),
        SpellLanguage::French => FRENCH.check(word),
        SpellLanguage::German => GERMAN.check(word),
        SpellLanguage::Spanish => SPANISH.check(word),
    }
}

fn dictionaries(language: SpellLanguage) -> Vec<&'static spellbook::Dictionary> {
    match language {
        SpellLanguage::Auto => vec![&ENGLISH, &FRENCH, &GERMAN, &SPANISH],
        SpellLanguage::English => vec![&ENGLISH],
        SpellLanguage::French => vec![&FRENCH],
        SpellLanguage::German => vec![&GERMAN],
        SpellLanguage::Spanish => vec![&SPANISH],
    }
}

/// One misspelled word: byte range in the block's text and the word itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Misspelling {
    pub range: Range<usize>,
    pub word: String,
}

/// Personal/ignored words compare case-insensitively; the apostrophe form does
/// not matter either.
pub fn normalize(word: &str) -> String {
    word.replace('’', "'").to_lowercase()
}

fn lookup_word(word: &str) -> String {
    word.replace('’', "'")
}

fn user_contains(user_words: &HashSet<String>, word: &str) -> bool {
    !word.is_empty() && user_words.contains(&normalize(word))
}

fn urlish(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let before2 = text[..start].chars().nth_back(1);
    let after = text[end..].chars().next();
    let after2 = text[end..].chars().nth(1);
    before == Some('@')
        || after == Some('@')
        || before == Some('.') && before2.is_some_and(|c| c.is_ascii_alphanumeric())
        || after == Some('.') && after2.is_some_and(|c| c.is_ascii_alphanumeric())
        || text[..start].ends_with("://")
        || text[..start].ends_with("www.")
}

fn digit_or_identifier_edge(text: &str, start: usize, end: usize) -> bool {
    let bad = |c: char| c.is_numeric() || c == '_';
    text[..start].chars().next_back().is_some_and(bad) || text[end..].chars().next().is_some_and(bad)
}

fn latin_letter(c: char) -> bool {
    c.is_alphabetic() && c.script() == Script::Latin
}

fn check_token(text: &str, start: usize, end: usize, user_words: &HashSet<String>, language: SpellLanguage) -> Option<Misspelling> {
    if start >= end || digit_or_identifier_edge(text, start, end) || urlish(text, start, end) {
        return None;
    }
    let original = &text[start..end];
    let lookup = lookup_word(original);
    let letters = original.chars().filter(|c| latin_letter(*c)).count();
    if letters == 0 || letters == 1 && !matches!(lookup.as_str(), "a" | "A" | "I") {
        return None;
    }
    if user_contains(user_words, &lookup) || dictionary_check(language, &lookup) {
        return None;
    }
    Some(Misspelling { range: start..end, word: original.to_string() })
}

fn excluded(rt: &RichText, range: &Range<usize>) -> bool {
    rt.spans().any(|(r, m)| {
        r.start < range.end
            && range.start < r.end
            && (m.code || m.inline.is_some() || m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del))
    })
}

/// Scan one rich-text paragraph. Words are Unicode Latin script plus internal
/// `'`/`’` and `-`; CJK text therefore never becomes one long false positive.
/// Inline code, inline objects and tracked deletions are not proofread.
pub fn scan(rt: &RichText, user_words: &HashSet<String>) -> Vec<Misspelling> {
    scan_language(rt, user_words, SpellLanguage::Auto)
}

/// Scan with one explicit proofreading language, or the supported union in Auto.
pub fn scan_language(rt: &RichText, user_words: &HashSet<String>, language: SpellLanguage) -> Vec<Misspelling> {
    let text = rt.text.as_str();
    let mut out = vec![];
    let mut start: Option<usize> = None;
    let mut end = 0usize;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (ix, (at, c)) in chars.iter().enumerate() {
        if latin_letter(*c) {
            if start.is_none() {
                start = Some(*at);
            }
            end = at + c.len_utf8();
            continue;
        }
        let continuing = start.is_some()
            && (is_combining_mark(*c)
                || matches!(c, '\'' | '’' | '-')
                    && chars.get(ix + 1).is_some_and(|(_, n)| latin_letter(*n)));
        if continuing {
            end = at + c.len_utf8();
            continue;
        }
        if let Some(s) = start.take()
            && let Some(miss) = check_token(text, s, end, user_words, language)
            && !excluded(rt, &miss.range)
        {
            out.push(miss);
        }
    }
    if let Some(s) = start
        && let Some(miss) = check_token(text, s, end, user_words, language)
        && !excluded(rt, &miss.range)
    {
        out.push(miss);
    }
    out
}

/// Whether one word is acceptable (used by the tests and the context menu).
pub fn check(word: &str, user_words: &HashSet<String>) -> bool {
    check_language(word, user_words, SpellLanguage::Auto)
}

/// Whether one word is acceptable in the selected proofreading language.
pub fn check_language(word: &str, user_words: &HashSet<String>, language: SpellLanguage) -> bool {
    let word = lookup_word(word);
    user_contains(user_words, &word) || dictionary_check(language, &word)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() { row[0] = i; }
    for j in 0..=b.len() { d[0][j] = j; }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let substitution = d[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(substitution);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

fn transfer_case(input: &str, suggestion: &str) -> String {
    let letters: Vec<char> = input.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| !c.is_lowercase()) {
        let mut out = String::new();
        for c in suggestion.chars() {
            out.extend(c.to_uppercase());
        }
        return out;
    }
    if letters.first().is_some_and(|c| c.is_uppercase()) && letters.iter().skip(1).all(|c| !c.is_uppercase()) {
        let mut out = String::new();
        for (ix, c) in suggestion.chars().enumerate() {
            if ix == 0 { out.extend(c.to_uppercase()); } else { out.push(c); }
        }
        return out;
    }
    suggestion.to_string()
}

/// Up to `limit` correction candidates, best first.
pub fn suggestions(word: &str, user_words: &HashSet<String>, limit: usize) -> Vec<String> {
    suggestions_language(word, user_words, limit, SpellLanguage::Auto)
}

/// Correction candidates in the selected language. Auto ranks candidates
/// across the supported dictionaries so a close foreign correction is not
/// hidden behind a worse English guess.
pub fn suggestions_language(word: &str, user_words: &HashSet<String>, limit: usize, language: SpellLanguage) -> Vec<String> {
    let original = word;
    let word = lookup_word(word);
    let input = word.to_lowercase();
    let mut candidates = vec![];
    for (dict_ix, dict) in dictionaries(language).iter().enumerate() {
        let mut base = vec![];
        dict.suggest(&input, &mut base);
        for (rank, raw) in base.into_iter().take(limit.max(8)).enumerate() {
            let s = transfer_case(&word, &raw);
            let s = if original.contains('’') { s.replace('\'', "’") } else { s };
            let distance = edit_distance(&input, &normalize(&s));
            candidates.push((distance, dict_ix, rank, s));
        }
    }
    if language == SpellLanguage::Auto {
        candidates.sort_by_key(|(distance, dict_ix, rank, _)| (*distance, *dict_ix, *rank));
    }
    let mut out = vec![];
    let mut seen = HashSet::new();
    for (_, _, _, s) in candidates {
        if user_contains(user_words, &s) || !seen.insert(normalize(&s)) {
            continue;
        }
        out.push(s);
        if out.len() == limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BlockKind, Marks, RichText, Tracked};

    fn no_user() -> HashSet<String> { HashSet::new() }

    #[test]
    fn scans_ascii_words_and_keeps_byte_ranges() {
        let rt = RichText::plain("Hello teh world.");
        let hits = scan(&rt, &no_user());
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].word, "teh");
        assert_eq!(&rt.text[hits[0].range.clone()], "teh");
    }

    #[test]
    fn accepts_contractions_hyphens_and_proper_capitalization() {
        let rt = RichText::plain("Don't stop well-known Alice Hello NASA.");
        assert!(scan(&rt, &no_user()).is_empty(), "{:?}", scan(&rt, &no_user()));
    }

    #[test]
    fn ignores_cjk_digits_urls_inline_code_and_tracked_deletions() {
        let mut rt = RichText::plain("你好 world abc123 teh ");
        rt.push("ignored", Marks { code: true, ..Default::default() });
        rt.push(" visible example.com/user@example.com ", Marks::default());
        rt.push("gone", Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: String::new(), author: String::new(), date: String::new() }), ..Default::default() });
        let hits = scan(&rt, &no_user());
        assert_eq!(hits.iter().map(|m| m.word.as_str()).collect::<Vec<_>>(), vec!["teh"]);
    }

    #[test]
    fn misspelling_word_keeps_the_source_bytes_for_replacement() {
        let rt = RichText::plain("can’tt");
        let hits = scan(&rt, &no_user());
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].word, "can’tt");
        assert_eq!(&rt.text[hits[0].range.clone()], "can’tt");
    }

    #[test]
    fn latin_accents_stay_inside_the_word_but_han_and_greek_do_not_scan() {
        let rt = RichText::plain("caféx 中文 Ελληνικά");
        let hits = scan(&rt, &no_user());
        assert_eq!(hits.iter().map(|m| m.word.as_str()).collect::<Vec<_>>(), vec!["caféx"]);
    }

    #[test]
    fn auto_accepts_supported_french_german_and_spanish_words() {
        let rt = RichText::plain("bonjour école français Guten Morgen Straße Deutsch hola gracias español");
        assert!(scan(&rt, &no_user()).is_empty(), "{:?}", scan(&rt, &no_user()));
    }

    #[test]
    fn auto_marks_foreign_misspellings_and_suggests_close_corrections() {
        let rt = RichText::plain("bonjor Deutch grasias");
        let hits = scan(&rt, &no_user());
        assert_eq!(hits.iter().map(|m| m.word.as_str()).collect::<Vec<_>>(), vec!["bonjor", "Deutch", "grasias"]);
        assert_eq!(suggestions("bonjor", &no_user(), 5)[0], "bonjour");
        assert!(suggestions("Deutch", &no_user(), 5).iter().any(|s| s == "Deutsch"));
        assert_eq!(suggestions("grasias", &no_user(), 5)[0], "gracias");
    }

    #[test]
    fn explicit_language_limits_the_active_dictionary() {
        assert!(check_language("bonjour", &no_user(), SpellLanguage::French));
        assert!(!check_language("bonjour", &no_user(), SpellLanguage::English));
        assert!(check_language("Guten", &no_user(), SpellLanguage::German));
        assert!(!check_language("Guten", &no_user(), SpellLanguage::English));
        assert!(check_language("gracias", &no_user(), SpellLanguage::Spanish));
        assert!(!check_language("gracias", &no_user(), SpellLanguage::English));
    }

    #[test]
    fn personal_dictionary_accepts_word_case_insensitively() {
        let mut user = HashSet::new();
        user.insert(normalize("PureOffice"));
        assert!(check("pureoffice", &user));
        assert!(scan(&RichText::plain("PureOffice"), &user).is_empty());
    }

    #[test]
    fn suggests_corrections() {
        let lower = suggestions("teh", &no_user(), 5);
        assert!(lower.iter().any(|s| s == "the"), "{lower:?}");
        let capitalized = suggestions("Teh", &no_user(), 5);
        assert!(capitalized.iter().any(|s| s == "The"), "{capitalized:?}");
        let upper = suggestions("TEH", &no_user(), 5);
        assert!(upper.iter().any(|s| s == "THE"), "{upper:?}");
        let curly = suggestions("can’tt", &no_user(), 5);
        assert!(curly.iter().any(|s| s == "can’t"), "{curly:?}");
    }

    #[test]
    fn block_text_wrapper_has_no_special_case() {
        // The scan input is rich text; the Writer decides which BlockKind is prose.
        let rt = RichText::plain("teh");
        assert_eq!(scan(&rt, &no_user()).len(), 1);
        let _ = BlockKind::Text;
    }
}
