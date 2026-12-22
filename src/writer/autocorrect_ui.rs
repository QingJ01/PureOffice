//! 审阅 › 自动更正选项: the switches and the 替换表, kept in the app data
//! folder (`autocorrect.json`); typing runs `AutoCorrect::fix` on the text
//! before the caret.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use gpui::*;
use pureoffice_core::autocorrect::AutoCorrect;
use std::cell::RefCell;

thread_local! {
    /// Loaded on first use; the UI thread owns it (tests get their own,
    /// switched off unless the test turns it on).
    static SETTINGS: RefCell<Option<AutoCorrect>> = const { RefCell::new(None) };
}

fn path() -> std::path::PathBuf { crate::office::app_dir().join("autocorrect.json") }

pub fn settings() -> AutoCorrect {
    SETTINGS.with(|s| s.borrow_mut().get_or_insert_with(|| {
        if cfg!(test) { return AutoCorrect { enabled: false, ..Default::default() }; }
        std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }).clone())
}

pub fn set_settings(ac: AutoCorrect) {
    if !cfg!(test) && let Ok(json) = serde_json::to_vec_pretty(&ac) { std::fs::write(path(), json).ok(); }
    SETTINGS.with(|s| *s.borrow_mut() = Some(ac));
}

impl WriterView {
    /// After a keystroke: fix the word / symbol just typed.
    pub(super) fn autocorrect_typed(&mut self) -> bool {
        let ac = settings();
        if !ac.enabled { return false; }
        let head = self.core.sel.head;
        if self.core.sel.anchor != head || self.core.is_code(head.block) || head.block == crate::editor::core::TITLE { return false; }
        let Some(fix) = self.core.autocorrect_fix(&ac) else { return false };
        self.core.autocorrect(head.block, &fix)
    }

    pub fn open_autocorrect_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ac = settings();
        let spec = FormSpec::new("dlg-autocorrect", "自动更正选项", "AutoCorrect options", vec![
            Row::check("enabled", "键入时自动更正", "Correct as you type", ac.enabled),
            Row::check("capitalize", "句首字母大写", "Capitalize the first letter of sentences", ac.capitalize),
            Row::check("symbols", "符号替换：(c) → ©、(r) → ®、(tm) → ™、--> → →", "Symbols: (c) → ©, (r) → ®, (tm) → ™, --> → →", ac.symbols),
            Row::check("dashes", "两个连字符（--）替换为破折号（—）", "Replace two hyphens (--) with a dash (—)", ac.dashes),
            Row::check("replace", "键入时按替换表更正（错别字、英文拼写）", "Replace text from the table (typos, misspellings)", ac.replace),
            Row::area("table", "替换表（每行“错误 → 正确”）", "Replacements (one “wrong → right” per line)", ac.table_text()),
        ]).button("reset", "恢复默认", "Restore defaults").width(520.);
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_autocorrect_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let ac = if v.action == Some("reset") { AutoCorrect::default() } else {
            AutoCorrect { enabled: v.check("enabled"), capitalize: v.check("capitalize"), symbols: v.check("symbols"), dashes: v.check("dashes"), replace: v.check("replace"), table: AutoCorrect::parse_table(v.text("table")) }
        };
        let n = ac.table.len();
        set_settings(ac);
        self.toast(&crate::localized_format!("自动更正已更新（替换表 {} 条）", "AutoCorrect updated ({} replacements)", n));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::WriterView;
    use crate::model::{Block, Document};
    use gpui::{Context, EntityInputHandler, TestAppContext, Window};

    #[gpui::test]
    fn typing_is_corrected_with_the_settings_from_the_dialog(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text("")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn typed(v: &mut WriterView, s: &str, window: &mut Window, cx: &mut Context<WriterView>) {
        for ch in s.chars() { v.replace_text_in_range(None, &ch.to_string(), window, cx); }
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let id = v.core.doc.blocks[0].id;
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, 0));
        typed(v, "teh ", window, cx);
        assert_eq!(v.core.doc.blocks[0].text.text, "teh ", "off in tests until switched on");
        // 确定 with the defaults switched on, plus an entry of our own.
        v.open_autocorrect_dialog(window, cx);
        let vals = v.dialogs.read(cx).form_values(cx).unwrap();
        assert!(!vals.check("enabled"));
        v.dialogs.update(cx, |d, cx| d.set_form_text("table", &format!("{}\n文挡 → 文档", vals.text("table")), cx));
        let mut vals = v.dialogs.read(cx).form_values(cx).unwrap();
        vals.checks.iter_mut().for_each(|(_, on)| *on = true);
        v.apply_form(&vals, window, cx);
        assert!(super::settings().table.iter().any(|(a, b)| a == "文挡" && b == "文档"));
        typed(v, "teh cat. it is (c) 2026 -- ok 新文挡", window, cx);
        assert_eq!(v.core.doc.blocks[0].text.text, "teh the cat. It is © 2026 — ok 新文档");
        // Undo takes back the last correction only.
        v.core.undo();
        assert_eq!(v.core.doc.blocks[0].text.text, "teh the cat. It is © 2026 — ok 新文挡");
        // With 修订 on, a word from before stays as deleted text; typing goes on after the new one.
        v.core.insert_text(" teh");
        v.core.set_tracking(true, "Ada");
        typed(v, " cat", window, cx);
        let text = &v.core.doc.blocks[0].text.text;
        assert!(text.ends_with(" tehthe cat"), "{text}");
        assert_eq!(v.core.sel.head.offset, text.len());
        let ribbon: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ribbon.contains(&"rb-autocorrect"));
        super::set_settings(pureoffice_core::autocorrect::AutoCorrect { enabled: false, ..Default::default() });
    }
}
