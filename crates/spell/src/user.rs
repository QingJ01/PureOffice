//! The user dictionary (添加到词典): a UTF-8 text file, one word per line,
//! `#` starts a comment. The app keeps it in its data directory; it is
//! never the system's learned-words list, which other apps share.

use crate::builtin::accepts;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Longest word accepted, in chars.
pub const MAX_WORD: usize = 64;

#[derive(Default, Debug, Clone)]
pub struct UserDict { path: Option<PathBuf>, words: Vec<String> }

impl UserDict {
    /// A dictionary that lives only in memory (tests, no data directory).
    pub fn memory() -> Self { UserDict::default() }

    /// Read `path`; a missing file is an empty dictionary, saved on the first add.
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let words = match std::fs::read_to_string(&path) {
            Ok(text) => parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e),
        };
        Ok(UserDict { path: Some(path), words })
    }

    pub fn path(&self) -> Option<&Path> { self.path.as_deref() }
    pub fn words(&self) -> &[String] { &self.words }

    /// Listed, with the list's case rules (pureoffice → PUREOFFICE; a word
    /// added in lower case also takes a capital).
    pub fn contains(&self, word: &str) -> bool {
        let w = crate::builtin::normalize(word);
        self.words.iter().any(|e| accepts(e, &w))
    }

    /// Add `word` and save; false when it was already there.
    pub fn add(&mut self, word: &str) -> io::Result<bool> {
        let w = clean(word)?;
        if self.words.contains(&w) { return Ok(false) }
        let mut words = self.words.clone();
        words.push(w);
        words.sort_by(|a, b| crate::builtin::cmp_key(a, b));
        self.save(&words)?;
        self.words = words;
        Ok(true)
    }

    /// Remove `word` (as written) and save; false when it was not there.
    pub fn remove(&mut self, word: &str) -> io::Result<bool> {
        let w = crate::builtin::normalize(word.trim());
        let words: Vec<String> = self.words.iter().filter(|e| **e != w).cloned().collect();
        if words.len() == self.words.len() { return Ok(false) }
        self.save(&words)?;
        self.words = words;
        Ok(true)
    }

    /// Written next to the target and renamed over it, so a crash never
    /// leaves half a file.
    fn save(&self, words: &[String]) -> io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
        let tmp = path.with_extension("tmp");
        let mut f = std::fs::File::create(&tmp)?;
        writeln!(f, "# PureOffice user dictionary: one word per line")?;
        for w in words { writeln!(f, "{w}")?; }
        f.sync_all()?;
        std::fs::rename(tmp, path)
    }
}

fn parse(text: &str) -> Vec<String> {
    let mut words: Vec<String> = text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty() && !l.contains(char::is_whitespace)).map(crate::builtin::normalize).collect();
    words.sort_by(|a, b| crate::builtin::cmp_key(a, b));
    words.dedup();
    words
}

fn clean(word: &str) -> io::Result<String> {
    let w = crate::builtin::normalize(word.trim());
    let bad = w.is_empty() || w.chars().count() > MAX_WORD || w.contains(|c: char| c.is_whitespace() || c == '#' || c.is_control());
    if bad { return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("not a word: {word:?}"))) }
    Ok(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn temp(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        std::env::temp_dir().join(format!("pureoffice-spell-{name}-{}-{stamp}", std::process::id()))
    }

    #[test]
    fn add_remove_and_reload() {
        let dir = temp("user");
        let path = dir.join("spell").join("user.dic");
        let mut d = UserDict::open(&path).unwrap();
        assert!(d.words().is_empty() && !path.exists());
        assert!(d.add("PureOffice").unwrap());
        assert!(!d.add("PureOffice").unwrap());
        assert!(d.add("gpui").unwrap());
        assert!(d.add("O’Neil").unwrap());
        assert!(d.contains("PureOffice") && d.contains("PUREOFFICE") && !d.contains("pureoffice"));
        assert!(d.contains("gpui") && d.contains("Gpui") && d.contains("GPUI"));
        assert!(d.contains("O'Neil") && d.contains("O’Neil"));
        let again = UserDict::open(&path).unwrap();
        assert_eq!(again.words(), ["gpui", "O'Neil", "PureOffice"]);
        assert!(d.remove("gpui").unwrap() && !d.remove("gpui").unwrap());
        assert_eq!(UserDict::open(&path).unwrap().words(), ["O'Neil", "PureOffice"]);
        assert!(!dir.join("spell").join("user.tmp").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rejects_non_words_and_reads_comments() {
        let mut d = UserDict::memory();
        for bad in ["", "  ", "two words", "a#b", &"x".repeat(MAX_WORD + 1)] { assert!(d.add(bad).is_err(), "{bad:?}"); }
        assert!(d.add(" padded ").unwrap() && d.contains("padded"));
        assert_eq!(parse("# header\nzeta\n\nalpha # note\nAlpha\nalpha\nnot ok\n"), ["Alpha", "alpha", "zeta"]);
        let dir = temp("unreadable");
        std::fs::create_dir_all(dir.join("user.dic")).unwrap();
        assert!(UserDict::open(dir.join("user.dic")).is_err());
        std::fs::remove_dir_all(dir).ok();
    }
}
