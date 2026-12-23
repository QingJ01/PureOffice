//! Splitting text into the words a spelling check looks at.
//!
//! Boundaries follow UAX #29 (`unicode-segmentation`): an apostrophe between
//! letters stays in the word (don't, O’Neil), a hyphen splits it (well-known
//! → well, known), combining marks stay with their letter. Skipped: single
//! letters; words with digits (MP3, 2nd) or all in capitals (NASA), both
//! optional; words joined by `.`, `_` or `:` (e.g, x86_64, file.txt); web,
//! mail and file addresses; and every word not written in Latin letters, so
//! 中文、日本語、한국어, Greek or Cyrillic are never flagged.

use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// What the check leaves alone (审阅 › 拼写检查选项).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// 忽略全部大写的单词 (NASA, HTML).
    pub ignore_uppercase: bool,
    /// 忽略包含数字的单词 (MP3, 2nd).
    pub ignore_digits: bool,
    /// 忽略网址、邮箱和文件路径.
    pub ignore_internet: bool,
}

impl Default for Options {
    fn default() -> Self { Options { ignore_uppercase: true, ignore_digits: true, ignore_internet: true } }
}

/// One word to check: its bytes in the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word<'a> {
    pub range: Range<usize>,
    pub text: &'a str,
    /// A hyphen follows (the `co` of co-operate, checked as a prefix).
    pub before_hyphen: bool,
}

/// The words of `text` worth checking, in order.
pub fn words<'a>(text: &'a str, opts: &Options) -> Vec<Word<'a>> {
    let skip = if opts.ignore_internet { addresses(text) } else { vec![] };
    let (mut out, mut k) = (vec![], 0);
    for (start, seg) in text.split_word_bound_indices() {
        let end = start + seg.len();
        while k < skip.len() && skip[k].end <= start { k += 1; }
        if k < skip.len() && skip[k].start < end { continue; }
        if !checkable(seg, opts) { continue; }
        out.push(Word { range: start..end, text: seg, before_hyphen: text[end..].starts_with(['-', '\u{2010}']) });
    }
    out
}

fn checkable(w: &str, o: &Options) -> bool {
    let mut letters = 0;
    for c in w.chars() {
        if is_latin(c) {
            letters += 1;
        } else if c.is_numeric() {
            if o.ignore_digits { return false; }
        } else if !(is_apostrophe(c) || is_mark(c) || is_invisible(c)) {
            return false;
        }
    }
    // NASA's is as much an abbreviation as NASA.
    let core = ["'s", "\u{2019}s", "'S", "\u{2019}S"].iter().find_map(|p| w.strip_suffix(p)).unwrap_or(w);
    let caps = || { let mut l = core.chars().filter(|c| is_latin(*c)); l.clone().count() >= 2 && l.all(char::is_uppercase) };
    letters >= 2 && !(o.ignore_uppercase && caps())
}

/// A Latin letter (ASCII, Latin-1, Extended-A/B and Additional, ligatures).
pub fn is_latin(c: char) -> bool {
    c.is_ascii_alphabetic()
        || matches!(c, '\u{C0}'..='\u{24F}' | '\u{1E00}'..='\u{1EFF}' | '\u{2C60}'..='\u{2C7F}' | '\u{A720}'..='\u{A7FF}' | '\u{AB30}'..='\u{AB6F}' | '\u{FB00}'..='\u{FB06}')
            && c != '\u{D7}' && c != '\u{F7}'
}

/// Apostrophes UAX #29 keeps inside words: ' ’ ‘ ʼ.
pub fn is_apostrophe(c: char) -> bool { matches!(c, '\'' | '\u{2019}' | '\u{2018}' | '\u{2BC}') }

/// Combining marks (the accent of a decomposed é).
pub fn is_mark(c: char) -> bool { matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}') }

/// Soft hyphen and zero-width characters: inside a word, not part of its spelling.
pub fn is_invisible(c: char) -> bool { matches!(c, '\u{AD}' | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}') }

/// CJK and full-width characters: they end an address (请访问https://a.cn获取).
fn is_wide(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}')
}

/// Byte ranges of web addresses, e-mail addresses, @mentions and file paths.
pub fn addresses(text: &str) -> Vec<Range<usize>> {
    let (mut out, mut start) = (vec![], None);
    for (ix, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        let sep = c.is_whitespace() || is_wide(c);
        match (start, sep) {
            (None, false) => start = Some(ix),
            (Some(s), true) => {
                if let Some(r) = address(&text[s..ix]) { out.push(s + r.start..s + r.end); }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// The address inside one space-free chunk, without the brackets and
/// sentence punctuation around it.
fn address(chunk: &str) -> Option<Range<usize>> {
    let lead = chunk.len() - chunk.trim_start_matches(['(', '[', '{', '<', '"', '\'', '\u{201C}', '\u{2018}', '\u{AB}']).len();
    let t = chunk[lead..].trim_end_matches([')', ']', '}', '>', '"', '\'', '\u{201D}', '\u{2019}', '\u{BB}', '.', ',', ';', ':', '!', '?']);
    let low = t.to_ascii_lowercase();
    let b = t.as_bytes();
    let url = t.contains("://") || ["www.", "mailto:", "file:", "tel:"].iter().any(|p| low.starts_with(p));
    let mail = t.contains('@');
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    let path = ["/", "~/", "./", "../"].iter().any(|p| t.starts_with(p)) || t.contains('\\') || drive || t.matches('/').count() >= 2;
    (url || mail || path).then(|| lead..lead + t.len())
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)] // ranges compared as lists of ranges
mod tests {
    use super::*;

    fn list(text: &str) -> Vec<&str> { words(text, &Options::default()).into_iter().map(|w| w.text).collect() }

    #[test]
    fn apostrophes_hyphens_and_punctuation() {
        assert_eq!(list("Don't stop—it's O’Neil's well-known rock'n'roll."), ["Don't", "stop", "it's", "O’Neil's", "well", "known", "rock'n'roll"]);
        // A trailing or leading apostrophe is quotation, not spelling.
        assert_eq!(list("the students' 'quoted' words"), ["the", "students", "quoted", "words"]);
        let w = words("co-operate re–enter", &Options::default());
        assert!(w[0].before_hyphen && !w[1].before_hyphen);
        assert_eq!(w[0].range, 0..2);
        assert_eq!(list("e.g. i.e. file.txt snake_case x86_64 k:a"), Vec::<&str>::new());
    }

    #[test]
    fn digits_capitals_and_single_letters() {
        assert_eq!(list("MP3 2nd 3.14 abc123 NASA HTML NASA's I a x ok"), ["ok"]);
        let all = Options { ignore_uppercase: false, ignore_digits: false, ignore_internet: true };
        let got: Vec<_> = words("MP3 NASA x86_64 2nd", &all).into_iter().map(|w| w.text).collect();
        assert_eq!(got, ["MP3", "NASA", "2nd"]);
        // Mixed case is checked; one capital among small letters is not "all capitals".
        assert_eq!(list("iPhone PureOffice THe"), ["iPhone", "PureOffice", "THe"]);
    }

    #[test]
    fn cjk_and_other_scripts_are_never_words() {
        assert_eq!(list("中文English混排日本語テキスト한국어"), ["English"]);
        assert_eq!(list("Ελληνικά русский текст שלום عربى ไทย"), Vec::<&str>::new());
        assert_eq!(list("ＦＵＬＬ width"), ["width"]);
        // Latin with diacritics, precomposed or decomposed, stays one word.
        assert_eq!(list("café nai\u{308}ve Ångström"), ["café", "nai\u{308}ve", "Ångström"]);
        // A soft hyphen does not split.
        assert_eq!(list("hy\u{AD}phen"), ["hy\u{AD}phen"]);
    }

    #[test]
    fn byte_ranges_are_exact() {
        let text = "中文 teh 文字 wrod.";
        let w = words(text, &Options::default());
        assert_eq!(w.iter().map(|w| &text[w.range.clone()]).collect::<Vec<_>>(), ["teh", "wrod"]);
        assert_eq!(w[0].range, 7..10);
    }

    #[test]
    fn addresses_are_skipped() {
        assert_eq!(list("see https://exmaple.com/pth?q=wrod and www.exmaple.org now"), ["see", "and", "now"]);
        assert_eq!(list("mail jhon.doe@exmaple.com or @jhon (http://x.io/a_b)."), ["mail", "or"]);
        assert_eq!(list("open /usr/shrae/dict or C:\\Usres\\me or ~/Docs and ./a/b"), ["open", "or", "or", "and"]);
        assert_eq!(list("and/or his/her"), ["and", "or", "his", "her"]);
        assert_eq!(list("请访问https://exmaple.cn获取teh"), ["teh"]);
        let keep = Options { ignore_internet: false, ..Options::default() };
        assert!(words("https://exmaple.com", &keep).iter().any(|w| w.text == "https"));
        assert_eq!(addresses("x (https://a.b/c)."), [3..16]);
    }
}
