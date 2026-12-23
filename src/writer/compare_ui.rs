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

    pub(super) fn save_comparison(&mut self, result: &Compared, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = match self.generated_docx(&result.doc) { Ok(b) => b, Err(e) => { self.toast(&e); cx.notify(); return; } };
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
    use crate::model::{Block, BlockKind, Document, TrackKind};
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
        // A picture imported into the app's media folder goes into the result;
        // one that can't be found refuses instead of dropping it.
        const PNG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82];
        let home = std::path::PathBuf::from(std::env::var_os("PURE_OFFICE_HOME").expect("PURE_OFFICE_HOME must isolate Writer test data"));
        let name = format!("assets/compare-{}.png", uuid::Uuid::new_v4());
        std::fs::create_dir_all(home.join("assets")).unwrap();
        std::fs::write(home.join(&name), PNG).unwrap();
        let image = |src: &str| Block::new(BlockKind::Image { src_kind: "path".into(), src: src.into(), width: Some(1.), height: Some(1.), caption: None, crop: None, wrap: None }, Default::default());
        let pictured = Document { blocks: vec![Block::text("图"), image(&name)], ..Default::default() };
        let bytes = v.generated_docx(&pictured).unwrap();
        assert!(pureoffice_opc::Package::read(&bytes).unwrap().has("word/media/image1.png"));
        assert!(v.generated_docx(&Document { blocks: vec![image("assets/missing.png")], ..Default::default() }).is_err());
        std::fs::remove_file(home.join(&name)).ok();
        std::fs::remove_dir_all(&dir).ok();
    }
}
