//! 自动更正: after a keystroke, the fix for the text just typed — 替换表
//! (英文拼写、中文错别字), 句首字母大写, (c) → ©, -- → —. The view applies it
//! as an undo step of its own (`Core::autocorrect`).

use crate::editor::core::{Core, Pos, Selection};
use crate::model::{BlockId, TrackKind};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AutoCorrect {
    pub enabled: bool,
    /// 句首字母大写.
    pub capitalize: bool,
    /// (c) → ©, (r) → ®, (tm) → ™, --> → →.
    pub symbols: bool,
    /// 两个连字符 → 破折号.
    pub dashes: bool,
    /// 键入时自动替换 (the table).
    pub replace: bool,
    pub table: Vec<(String, String)>,
}

impl Default for AutoCorrect {
    fn default() -> Self {
        AutoCorrect { enabled: true, capitalize: true, symbols: true, dashes: true, replace: true, table: default_table() }
    }
}

/// The built-in 替换表: common English misspellings and 中文错别字 (成语、
/// 常用词的常见误写).
pub fn default_table() -> Vec<(String, String)> {
    const PAIRS: &[(&str, &str)] = &[
        ("i", "I"), ("teh", "the"), ("adn", "and"), ("taht", "that"), ("hte", "the"), ("recieve", "receive"), ("seperate", "separate"),
        ("definately", "definitely"), ("occured", "occurred"), ("untill", "until"), ("wich", "which"), ("becuase", "because"),
        ("accross", "across"), ("acheive", "achieve"), ("beleive", "believe"), ("freind", "friend"), ("goverment", "government"),
        ("wierd", "weird"), ("thier", "their"), ("alot", "a lot"), ("tommorow", "tomorrow"), ("neccessary", "necessary"),
        ("occassion", "occasion"), ("enviroment", "environment"), ("begining", "beginning"), ("calender", "calendar"),
        ("existance", "existence"), ("independant", "independent"), ("publically", "publicly"), ("truely", "truly"),
        ("再接再励", "再接再厉"), ("迫不急待", "迫不及待"), ("一股作气", "一鼓作气"), ("按步就班", "按部就班"), ("甘败下风", "甘拜下风"),
        ("莫明其妙", "莫名其妙"), ("默守成规", "墨守成规"), ("谈笑风声", "谈笑风生"), ("走头无路", "走投无路"), ("世外桃园", "世外桃源"),
        ("名列前矛", "名列前茅"), ("出奇不意", "出其不意"), ("穿流不息", "川流不息"), ("变本加历", "变本加厉"), ("一愁莫展", "一筹莫展"),
        ("记忆尤新", "记忆犹新"), ("美仑美奂", "美轮美奂"), ("必竟", "毕竟"), ("松驰", "松弛"), ("安祥", "安详"), ("暴燥", "暴躁"),
        ("幅射", "辐射"), ("渲泄", "宣泄"), ("即然", "既然"), ("委屈求全", "委曲求全"), ("食不裹腹", "食不果腹"),
        ("矫揉造做", "矫揉造作"), ("滥芋充数", "滥竽充数"), ("流连忘反", "流连忘返"), ("床第之间", "床笫之间"), ("不径而走", "不胫而走"),
    ];
    PAIRS.iter().filter(|(a, b)| a != b).map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

/// A fix: replace `range` (bytes of the text before the caret) with `with`.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix { pub range: Range<usize>, pub with: String }

fn is_boundary(c: char) -> bool { c.is_whitespace() || (c.is_ascii_punctuation() && c != '\'' && c != '-') || "，。！？；：、）】》”’".contains(c) }

/// Ends a sentence: the next word starts one.
fn sentence_end(c: char) -> bool { matches!(c, '.' | '!' | '?' | '。' | '！' | '？') }

/// Keep the case the word was typed in: Teh → The, TEH → THE.
fn match_case(typed: &str, fix: &str) -> String {
    if typed.len() > 1 && typed.chars().all(|c| !c.is_lowercase()) && typed.chars().any(char::is_uppercase) { return fix.to_uppercase(); }
    if typed.chars().next().is_some_and(char::is_uppercase) { let mut c = fix.chars(); return c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default(); }
    fix.to_string()
}

impl AutoCorrect {
    /// The fix for `before`, the paragraph text up to the caret whose last
    /// character was just typed.
    pub fn fix(&self, before: &str) -> Option<Fix> {
        if !self.enabled || before.is_empty() { return None; }
        let typed = before.chars().last()?;
        let end = before.len();
        if self.symbols {
            let lower = before.to_lowercase();
            for (key, sym) in [("(c)", "©"), ("(r)", "®"), ("(tm)", "™"), ("-->", "→"), ("<--", "←"), ("==>", "⇒")] {
                if lower.ends_with(key) && before.is_char_boundary(end - key.len()) { return Some(Fix { range: end - key.len()..end, with: sym.into() }); }
            }
        }
        // 中文错别字 need no word boundary (an IME commit ends with them).
        if self.replace && !typed.is_ascii() {
            for (from, to) in &self.table {
                if !from.is_ascii() && before.ends_with(from.as_str()) { return Some(Fix { range: end - from.len()..end, with: to.clone() }); }
            }
        }
        if self.dashes && typed != '-' && before.len() >= 3 {
            let head = &before[..end - typed.len_utf8()];
            if head.ends_with("--") && !head.ends_with("---") && head.len() > 2 { return Some(Fix { range: head.len() - 2..head.len(), with: "—".into() }); }
        }
        if !is_boundary(typed) { return None; }
        // The word just finished.
        let head = &before[..end - typed.len_utf8()];
        let start = head.char_indices().rev().take_while(|(_, c)| c.is_ascii_alphabetic() || *c == '\'').last().map(|(i, _)| i)?;
        let word = &head[start..];
        if word.is_empty() { return None; }
        let mut fixed = word.to_string();
        if self.replace && let Some((_, to)) = self.table.iter().find(|(from, _)| from.is_ascii() && from.eq_ignore_ascii_case(word)) {
            fixed = if word == "i" { to.clone() } else { match_case(word, to) };
        }
        if self.capitalize && fixed.chars().next().is_some_and(|c| c.is_ascii_lowercase()) {
            let prev = head[..start].trim_end();
            // After e.g. / Mr. the next word goes on the same sentence.
            let token = prev.split_whitespace().last().unwrap_or("").trim_end_matches(sentence_end);
            let abbrev = token.contains('.') || (token.is_ascii() && token.chars().filter(char::is_ascii_alphabetic).count() <= 1) || ["mr", "mrs", "ms", "dr", "vs", "etc", "no", "st", "prof"].contains(&token.to_ascii_lowercase().as_str());
            let first = prev.is_empty() || (prev.len() < head[..start].len() && prev.chars().last().is_some_and(sentence_end) && !prev.ends_with("...") && !abbrev);
            if first { let mut c = fixed.chars(); fixed = c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default(); }
        }
        (fixed != word).then(|| Fix { range: start..start + word.len(), with: fixed })
    }

    /// The table as the settings box shows it: one `from → to` per line.
    pub fn table_text(&self) -> String { self.table.iter().map(|(a, b)| format!("{a} → {b}")).collect::<Vec<_>>().join("\n") }

    /// Lines `from → to` (also `=>`, a tab); blank and malformed lines skipped.
    pub fn parse_table(text: &str) -> Vec<(String, String)> {
        text.lines().filter_map(|l| {
            let (a, b) = l.split_once('→').or_else(|| l.split_once("=>")).or_else(|| l.split_once('\t'))?;
            let (a, b) = (a.trim(), b.trim());
            (!a.is_empty() && !b.is_empty() && a != b).then(|| (a.to_string(), b.to_string()))
        }).collect()
    }
}

impl Core {
    /// The fix for what was just typed before the caret. Text 修订 keeps as
    /// deleted is not read: `teh` corrected to `The` is not the word `tehThe`.
    pub fn autocorrect_fix(&self, ac: &AutoCorrect) -> Option<Fix> {
        let head = self.sel.head;
        if self.sel.anchor != head { return None; }
        let text = self.text_of(head.block)?;
        // What is left, and where each piece of it starts here and there.
        let (mut live, mut pieces) = (String::new(), vec![]);
        for (r, marks) in text.spans().take_while(|(r, _)| r.start < head.offset) {
            if marks.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del) { continue; }
            pieces.push((live.len(), r.start));
            live.push_str(text.text.get(r.start..r.end.min(head.offset))?);
        }
        let fix = ac.fix(&live)?;
        let (a, b) = (pieces.iter().rfind(|p| p.0 <= fix.range.start)?, pieces.iter().rfind(|p| p.0 < fix.range.end)?);
        let range = a.1 + fix.range.start - a.0..b.1 + fix.range.end - b.0;
        // A word with a deletion inside stays as it was typed.
        (range.len() == fix.range.len()).then_some(Fix { range, with: fix.with })
    }

    /// Apply `fix` to the text before the caret in `block` as an undo step
    /// of its own (the caret stays after what was typed).
    pub fn autocorrect(&mut self, block: BlockId, fix: &Fix) -> bool {
        let caret = self.sel.head;
        if caret.block != block || self.sel.anchor != self.sel.head || fix.range.end > caret.offset { return false; }
        let generation = self.generation;
        self.break_coalescing();
        let pending = self.pending_marks.take();
        self.replace_in_block(block, fix.range.clone(), &fix.with);
        self.pending_marks = pending;
        self.break_coalescing();
        if self.generation == generation { return false; }
        // From where the new text ends: with 修订 on the old text may still be before it.
        let offset = (self.sel.head.offset + caret.offset - fix.range.end).min(self.len_of(block));
        self.sel = Selection::caret(Pos::new(block, offset));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Document};

    fn run(ac: &AutoCorrect, typed: &str) -> String {
        let mut s = String::new();
        for c in typed.chars() {
            s.push(c);
            if let Some(f) = ac.fix(&s) { s.replace_range(f.range, &f.with); }
        }
        s
    }

    #[test]
    fn typing_fixes_words_sentences_symbols_and_dashes() {
        let ac = AutoCorrect::default();
        assert_eq!(run(&ac, "teh cat. it is (c) 2026 -- ok"), "The cat. It is © 2026 — ok");
        assert_eq!(run(&ac, "Teh end and TEH "), "The end and THE ");
        assert_eq!(run(&ac, "i think so "), "I think so ");
        assert_eq!(run(&ac, "我们要再接再励"), "我们要再接再厉");
        assert_eq!(run(&ac, "e.g. this --> that "), "E.g. this → that ");
        assert_eq!(run(&ac, "x a---b "), "X a---b ", "three hyphens stay");
        let off = AutoCorrect { capitalize: false, symbols: false, dashes: false, replace: false, ..Default::default() };
        assert_eq!(run(&off, "teh (c) -- x "), "teh (c) -- x ");
        let parsed = AutoCorrect::parse_table("abc → abd\nbad line\nx => y\n\n");
        assert_eq!(parsed, [("abc".into(), "abd".into()), ("x".into(), "y".into())]);
        assert_eq!(AutoCorrect::parse_table(&ac.table_text()), ac.table);
    }

    #[test]
    fn the_core_applies_a_fix_as_its_own_undo_step() {
        let mut c = Core::new(Document { blocks: vec![Block::text("")], ..Default::default() });
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 0));
        c.insert_text("teh");
        c.insert_text(" ");
        let fix = AutoCorrect::default().fix(&c.doc.blocks[0].text.text).unwrap();
        assert!(c.autocorrect(id, &fix));
        assert_eq!(c.doc.blocks[0].text.text, "The ");
        assert_eq!(c.sel.head.offset, 4);
        c.undo();
        assert_eq!(c.doc.blocks[0].text.text, "teh ", "undo takes back only the correction");
    }

    /// 修订 keeps the corrected word as deleted text: typing goes on after
    /// the correction, and what was deleted is not corrected again.
    #[test]
    fn corrections_with_tracked_changes_keep_the_caret_after_what_was_typed() {
        let start = |text: &str| {
            let mut c = Core::new(Document { blocks: vec![Block::text(text)], ..Default::default() });
            c.sel = Selection::caret(Pos::new(c.doc.blocks[0].id, text.len()));
            c.set_tracking(true, "A");
            c
        };
        let typed = |c: &mut Core, s: &str| for ch in s.chars() {
            c.insert_text(&ch.to_string());
            if let Some(f) = c.autocorrect_fix(&AutoCorrect::default()) { let id = c.sel.head.block; assert!(c.autocorrect(id, &f)); }
        };
        let live = |c: &Core| { let t = &c.doc.blocks[0].text; t.spans().filter(|(_, m)| m.tracked.as_ref().is_none_or(|t| t.kind != TrackKind::Del)).map(|(r, _)| &t.text[r]).collect::<String>() };
        let mut c = start("teh");
        typed(&mut c, " ");
        assert_eq!((c.doc.blocks[0].text.text.as_str(), c.sel.head.offset), ("tehThe ", 7));
        typed(&mut c, "cat");
        assert_eq!((c.doc.blocks[0].text.text.as_str(), c.sel.head.offset), ("tehThe cat", 10));
        // Back to the end of the corrected word and on: it is `The` now.
        for _ in 0..4 { c.backspace(); }
        typed(&mut c, " dog. adn ");
        assert_eq!((c.doc.blocks[0].text.text.as_str(), live(&c).as_str()), ("tehThe dog. And ", "The dog. And "));
        // Chinese, a symbol and a dash, begun before 修订 was on.
        for (text, more, whole, left) in [("再接再", "励，好", "再接再再接再厉，好", "再接再厉，好"), ("见(c", ")！", "见(c©！", "见©！"), ("a--", "b c", "a--—b c", "a—b c")] {
            let mut c = start(text);
            typed(&mut c, more);
            assert_eq!((c.doc.blocks[0].text.text.as_str(), live(&c).as_str(), c.sel.head.offset), (whole, left, whole.len()));
        }
        // Deleted text and what is typed after it make no word or symbol together.
        let mut c = start("x (c");
        for _ in 0..2 { c.backspace(); }
        typed(&mut c, ") ");
        assert_eq!((c.doc.blocks[0].text.text.len(), live(&c).as_str()), ("x (c) ".len(), "x ) "));
        // Off again, a word with a deletion inside is left alone and keeps it.
        let mut c = start("tehx");
        let id = c.doc.blocks[0].id;
        c.replace_in_block(id, 1..2, "");
        c.replace_in_block(id, 2..3, "");
        c.set_tracking(false, "A");
        c.sel = Selection::caret(Pos::new(id, 4));
        let before = c.doc.blocks[0].text.clone();
        assert!(c.autocorrect_fix(&AutoCorrect { table: vec![("tx".into(), "text".into())], capitalize: false, ..Default::default() }).is_none());
        c.insert_text(" ");
        assert!(c.autocorrect_fix(&AutoCorrect { table: vec![("tx".into(), "text".into())], capitalize: false, ..Default::default() }).is_none());
        assert_eq!(c.doc.blocks[0].text.slice(0..4), before);
    }
}
