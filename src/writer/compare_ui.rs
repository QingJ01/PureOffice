//! 审阅 › 比较: the open document (修订的文档) against an original picked
//! from disk; the result, with the differences as tracked changes, is saved
//! as a new .docx and opened as a tab.

use super::WriterView;
use crate::settings::tr;
use gpui::*;
use pureoffice_core::compare::{self, Compared};
use std::path::{Path, PathBuf};

impl WriterView {
    /// The comparison of `original` (a file) with this document.
    pub fn compare_with(&self, original: &Path) -> Result<Compared, String> {
        let opened = crate::crypt::read(original).map_err(|e| e.to_string())?;
        let (old, ..) = super::docview::open_path(original, &opened)?;
        let secs = pureoffice_core::time::now();
        let (y, mo, d, h, mi) = pureoffice_core::time::civil((secs as i64 - pureoffice_core::time::local_offset()).max(0) as u64);
        Ok(compare::compare(&old, &self.core.doc, &self.core.doc.tracking.author, &format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{:02}Z", secs % 60)))
    }

    /// 比较文档…: pick the original, then where to save the result.
    pub fn pick_compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::devtools::take_pick().and_then(|p| p.into_iter().next());
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("选择原文档", "Choose the original document").into()), extensions: None }));
        cx.spawn_in(window, async move |this, cx| {
            let original = match rx { Some(rx) => match rx.await { Ok(Ok(Some(p))) => p.into_iter().next(), _ => None }, None => picked };
            let Some(original) = original else { return };
            this.update_in(cx, |v, window, cx| v.compare_and_save(original, window, cx)).ok();
        }).detach();
    }

    fn compare_and_save(&mut self, original: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let result = match self.compare_with(&original) { Ok(r) => r, Err(e) => { self.toast(&crate::localized_format!("无法比较：{}", "Could not compare: {}", e)); cx.notify(); return; } };
        let name = format!("{}-{}.docx", self.document_title().replace(['/', ':', '\\'], "_"), tr("比较结果", "comparison"));
        let picked = crate::transfer::save_path(&name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picked.await else { return };
            this.update_in(cx, |v, window, cx| v.save_comparison(&result, path, window, cx)).ok();
        }).detach();
    }

    fn save_comparison(&mut self, result: &Compared, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = pureoffice_core::docx::export(&result.doc, &pureoffice_core::docx::Options { page: Some(self.page_setup()), ..Default::default() }).bytes;
        self.write_and_open(path, bytes, window, cx);
        let mut note = crate::localized_format!("比较完成：{} 处插入，{} 处删除", "Compared: {} insertions, {} deletions", result.insertions, result.deletions);
        if result.objects > 0 { note += &crate::localized_format!("；{} 个对象按修订版保留", "; {} objects kept from the revised document", result.objects); }
        self.toast(&note);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::WriterView;
    use crate::model::{Block, Document, TrackKind};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn compare_against_a_file_saves_tracked_changes(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text("合同金额为一百元。"), Block::text("新增条款。")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let dir = std::env::temp_dir().join(format!("pureoffice-compare-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("原文.docx");
        let old = Document { blocks: vec![Block::text("合同金额为五十元。")], ..Default::default() };
        std::fs::write(&original, pureoffice_core::docx::export(&old, &Default::default()).bytes).unwrap();
        let result = v.compare_with(&original).unwrap();
        assert!(result.insertions >= 2 && result.deletions >= 1);
        let out = dir.join("比较.docx");
        v.save_comparison(&result, out.clone(), window, cx);
        let back = pureoffice_core::docx::import(&std::fs::read(&out).unwrap(), &Default::default()).unwrap().doc;
        let runs: Vec<_> = back.blocks.iter().flat_map(|b| b.text.spans().filter_map(|(r, m)| m.tracked.as_ref().map(|t| (t.kind, b.text.text[r].to_string()))).collect::<Vec<_>>()).collect();
        assert!(runs.contains(&(TrackKind::Del, "五十".into())) || runs.contains(&(TrackKind::Del, "五".into())), "{runs:?}");
        assert!(runs.iter().any(|(k, t)| *k == TrackKind::Ins && t.contains("新增条款")), "{runs:?}");
        let ribbon: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ribbon.contains(&"rb-compare"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
