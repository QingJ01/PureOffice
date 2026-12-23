//! Spell checking for PureOffice's editors, without GPUI.
//!
//! [`words`] splits text into the words worth checking; a [`Speller`] says
//! which are misspelled and suggests corrections. For each word it asks, in
//! order: the session's 全部忽略 list, the user dictionary ([`UserDict`]),
//! a [`Backend`] (the app passes macOS's NSSpellChecker), and the built-in
//! English list ([`Builtin`]) when there is no backend or it cannot answer.

mod builtin;
mod distance;
mod user;
mod words;

pub use builtin::{Builtin, HEADER, MAX_RANK, Shape, cmp_key};
pub use user::{MAX_WORD, UserDict};
pub use words::{Options, Word, addresses, words};

use std::collections::{HashMap, HashSet};
use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

/// A spelling service outside this crate (the operating system's).
pub trait Backend: Send + Sync {
    /// Whether `word` (one word from [`words`]) is spelled right; None when
    /// the service cannot answer now, and the built-in list decides.
    fn check(&self, word: &str) -> Option<bool>;
    /// Corrections for `word`, best first; None as for `check`.
    fn suggest(&self, word: &str) -> Option<Vec<String>>;
}

/// Prefixes written with a hyphen: the `co` of co-operate is no misspelling.
const PREFIXES: &[&str] = &[
    "anti", "co", "counter", "de", "ex", "extra", "hyper", "inter", "intra", "mega", "micro", "mid", "mini", "multi", "non", "over", "post", "pre", "pro", "re", "self", "semi", "sub",
    "super", "trans", "ultra", "un", "under",
];

/// Verdicts remembered per word; past this many the memo starts over.
const MEMO_CAP: usize = 100_000;

pub struct Speller {
    backend: Option<Box<dyn Backend>>,
    opts: RwLock<Options>,
    user: RwLock<UserDict>,
    /// 全部忽略, lower case, for this session.
    ignored: RwLock<HashSet<String>>,
    memo: Mutex<HashMap<String, bool>>,
    generation: AtomicU64,
}

impl Speller {
    pub fn new(backend: Option<Box<dyn Backend>>, user: UserDict) -> Self {
        Speller { backend, opts: RwLock::new(Options::default()), user: RwLock::new(user), ignored: Default::default(), memo: Default::default(), generation: AtomicU64::new(0) }
    }

    /// The built-in list only, with an in-memory user dictionary.
    pub fn builtin() -> Self { Speller::new(None, UserDict::memory()) }

    pub fn options(&self) -> Options { *self.opts.read().unwrap() }

    pub fn set_options(&self, o: Options) {
        *self.opts.write().unwrap() = o;
        self.bump();
    }

    /// Changes whenever a verdict may have changed (options, user
    /// dictionary, 全部忽略): views drop their cached squiggles.
    pub fn generation(&self) -> u64 { self.generation.load(Ordering::Relaxed) }

    fn bump(&self) { self.generation.fetch_add(1, Ordering::Relaxed); }

    /// Whether one word is spelled right.
    pub fn is_correct(&self, word: &str) -> bool {
        let w = builtin::normalize(word);
        let own = |w: &str| self.ignored.read().unwrap().contains(&w.to_lowercase()) || self.user.read().unwrap().contains(w);
        if own(&w) || possessive(&w).is_some_and(own) { return true }
        if let Some(v) = self.memo.lock().unwrap().get(&w) { return *v }
        let (verdict, keep) = match self.backend.as_ref().and_then(|b| b.check(&w)) {
            Some(v) => (v, true),
            None => (Builtin::get().check(&w), self.backend.is_none()),
        };
        if keep {
            let mut memo = self.memo.lock().unwrap();
            if memo.len() >= MEMO_CAP { memo.clear() }
            memo.insert(w, verdict);
        }
        verdict
    }

    /// Byte ranges of the misspelled words in `text`, in order.
    pub fn misspelled(&self, text: &str) -> Vec<Range<usize>> {
        let opts = self.options();
        words(text, &opts).into_iter().filter(|w| !(w.before_hyphen && PREFIXES.contains(&w.text.to_lowercase().as_str())) && !self.is_correct(w.text)).map(|w| w.range).collect()
    }

    /// The misspelled word at byte `ix` (inside it or just after it): what
    /// a right-click on `ix` offers corrections for.
    pub fn misspelled_at(&self, text: &str, ix: usize) -> Option<Range<usize>> {
        self.misspelled(text).into_iter().find(|r| r.start <= ix && ix <= r.end)
    }

    /// Up to `max` corrections, best first: close user-dictionary words,
    /// then the backend's guesses (the built-in list's without one).
    pub fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        let w = builtin::normalize(word);
        if let Some(base) = possessive(&w) && !base.is_empty() {
            let tail = &word[word.len() - word.chars().rev().take(2).map(char::len_utf8).sum::<usize>()..];
            return self.suggest(base, max).into_iter().map(|s| format!("{s}{tail}")).collect();
        }
        let shape = Shape::of(&w);
        let lower: Vec<char> = w.to_lowercase().chars().collect();
        let mut near: Vec<(f32, String)> = vec![];
        let mut scratch = distance::Scratch::default();
        for u in self.user.read().unwrap().words() {
            let ul: Vec<char> = u.to_lowercase().chars().collect();
            if let Some(d) = distance::distance(&lower, &ul, 2., &mut scratch) && *u != w {
                near.push((d, if Shape::of(u) == Shape::Lower { shape.apply(u) } else { u.clone() }));
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let main = self.backend.as_ref().and_then(|b| b.suggest(&w)).filter(|v| !v.is_empty()).unwrap_or_else(|| Builtin::get().suggest(&w, max));
        let (close, far): (Vec<_>, Vec<_>) = near.into_iter().partition(|(d, _)| *d <= 1.);
        let mut out: Vec<String> = vec![];
        for s in close.into_iter().map(|x| x.1).chain(main).chain(far.into_iter().map(|x| x.1)) {
            if s != w && !out.contains(&s) { out.push(s) }
            if out.len() >= max { break }
        }
        out
    }

    /// 添加到词典: saved to the user dictionary file; false when already there.
    pub fn add_word(&self, word: &str) -> io::Result<bool> {
        let added = self.user.write().unwrap().add(word)?;
        if added { self.bump() }
        Ok(added)
    }

    pub fn remove_word(&self, word: &str) -> io::Result<bool> {
        let removed = self.user.write().unwrap().remove(word)?;
        if removed { self.bump() }
        Ok(removed)
    }

    pub fn user_words(&self) -> Vec<String> { self.user.read().unwrap().words().to_vec() }

    /// 全部忽略: every spelling of `word`, in any case, until the app quits.
    pub fn ignore_all(&self, word: &str) {
        if self.ignored.write().unwrap().insert(builtin::normalize(word).to_lowercase()) { self.bump() }
    }

    pub fn is_ignored(&self, word: &str) -> bool { self.ignored.read().unwrap().contains(&builtin::normalize(word).to_lowercase()) }
}

/// `word` without a final 's (teacher's → teacher).
fn possessive(word: &str) -> Option<&str> { word.strip_suffix("'s").or_else(|| word.strip_suffix("'S")) }

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)] // ranges compared as lists of ranges
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    /// Knows "hello" and "speling"-free English: everything else wrong.
    struct Fake { calls: Arc<AtomicUsize>, answer: bool }

    impl Backend for Fake {
        fn check(&self, word: &str) -> Option<bool> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.answer.then_some(matches!(word, "hello" | "world" | "colour"))
        }
        fn suggest(&self, word: &str) -> Option<Vec<String>> { self.answer.then(|| vec![format!("{word}-fixed"), "hello".into()]) }
    }

    #[test]
    fn misspelled_ranges_in_mixed_text() {
        let s = Speller::builtin();
        let text = "Teh quick brwon fox — 中文段落 jumps ovr the lazy dog. NASA's co-operate re-enter wrod-play https://exmaple.com";
        let got: Vec<&str> = s.misspelled(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(got, ["Teh", "brwon", "ovr", "wrod"]);
        assert_eq!(s.misspelled_at(text, 1).map(|r| &text[r]), Some("Teh"));
        assert_eq!(s.misspelled_at(text, 3).map(|r| &text[r]), Some("Teh"));
        assert_eq!(s.misspelled_at(text, 5), None);
        assert!(s.misspelled("").is_empty() && s.misspelled("全是中文，没有英文。").is_empty());
    }

    #[test]
    fn user_dictionary_and_ignore_all() {
        let s = Speller::builtin();
        let g = s.generation();
        assert!(!s.is_correct("gpui") && !s.is_correct("PureOffice"));
        assert!(s.add_word("PureOffice").unwrap() && !s.add_word("PureOffice").unwrap());
        assert!(s.generation() > g);
        assert!(s.is_correct("PureOffice") && s.is_correct("PureOffice's") && s.is_correct("PureOffice’s"));
        s.ignore_all("gpui");
        assert!(s.is_correct("gpui") && s.is_correct("GPUI") && s.is_ignored("Gpui"));
        assert_eq!(s.misspelled("PureOffice uses gpui and teh"), [25..28]);
        assert_eq!(s.user_words(), ["PureOffice"]);
        assert!(s.remove_word("PureOffice").unwrap() && !s.is_correct("PureOffice"));
        assert!(s.add_word("two words").is_err());
    }

    #[test]
    fn backend_answers_first_and_is_remembered() {
        let calls = Arc::new(AtomicUsize::new(0));
        let s = Speller::new(Some(Box::new(Fake { calls: calls.clone(), answer: true })), UserDict::memory());
        assert!(s.is_correct("colour") && !s.is_correct("the"));
        assert!(s.is_correct("colour"));
        assert_eq!(calls.load(Ordering::Relaxed), 2, "second colour comes from the memo");
        assert_eq!(s.suggest("wrod", 5), ["wrod-fixed", "hello"]);
        s.add_word("wordy").unwrap();
        assert_eq!(s.suggest("wrody", 2), ["wordy", "wrody-fixed"]);
        // A backend that cannot answer falls back to the built-in list, unremembered.
        let calls = Arc::new(AtomicUsize::new(0));
        let s = Speller::new(Some(Box::new(Fake { calls: calls.clone(), answer: false })), UserDict::memory());
        assert!(s.is_correct("the") && s.is_correct("the") && !s.is_correct("teh"));
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert_eq!(s.suggest("teh", 3).first().map(String::as_str), Some("the"));
    }

    #[test]
    fn options_change_what_is_checked() {
        let s = Speller::builtin();
        assert!(s.misspelled("XYZQ MP3x").is_empty());
        s.set_options(Options { ignore_uppercase: false, ignore_digits: false, ignore_internet: true });
        assert_eq!(s.misspelled("XYZQ MP3x"), [0..4, 5..9]);
    }

    #[test]
    fn suggestions_keep_possessive_and_case() {
        let s = Speller::builtin();
        assert_eq!(s.suggest("teh's", 1), ["the's"]);
        assert_eq!(s.suggest("Teh’s", 1), ["The’s"]);
        assert_eq!(s.suggest("Recieve", 1), ["Receive"]);
        assert!(s.suggest("the", 3).iter().all(|x| x != "the"));
    }
}
