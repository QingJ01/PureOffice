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

static DICTIONARY: LazyLock<spellbook::Dictionary> = LazyLock::new(|| {
    spellbook::Dictionary::new(include_str!("../dict/en_US.aff"), include_str!("../dict/en_US.dic")).expect("bundled en_US dictionary must parse")
});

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

fn check_token(text: &str, start: usize, end: usize, user_words: &HashSet<String>) -> Option<Misspelling> {
    if start >= end || digit_or_identifier_edge(text, start, end) || urlish(text, start, end) {
        return None;
    }
    let original = &text[start..end];
    let lookup = lookup_word(original);
    let letters = original.chars().filter(|c| latin_letter(*c)).count();
    if letters == 0 || letters == 1 && !matches!(lookup.as_str(), "a" | "A" | "I") {
        return None;
    }
    if user_contains(user_words, &lookup) || DICTIONARY.check(&lookup) {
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
            && let Some(miss) = check_token(text, s, end, user_words)
            && !excluded(rt, &miss.range)
        {
            out.push(miss);
        }
    }
    if let Some(s) = start
        && let Some(miss) = check_token(text, s, end, user_words)
        && !excluded(rt, &miss.range)
    {
        out.push(miss);
    }
    out
}

/// Whether one word is acceptable (used by the tests and the context menu).
pub fn check(word: &str, user_words: &HashSet<String>) -> bool {
    let word = lookup_word(word);
    user_contains(user_words, &word) || DICTIONARY.check(&word)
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
    let original = word;
    let word = lookup_word(word);
    let mut base = vec![];
    DICTIONARY.suggest(&word.to_lowercase(), &mut base);
    let mut out: Vec<_> = base
        .into_iter()
        .map(|s| {
            let s = transfer_case(&word, &s);
            if original.contains('’') { s.replace('\'', "’") } else { s }
        })
        .collect();
    out.retain(|s| !user_contains(user_words, s));
    out.truncate(limit);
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
        let rt = RichText::plain("café 中文 Ελληνικά");
        let hits = scan(&rt, &no_user());
        assert_eq!(hits.iter().map(|m| m.word.as_str()).collect::<Vec<_>>(), vec!["café"]);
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
