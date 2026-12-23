//! 邮件 › 邮件合并: pick a CSV / workbook data source, insert `MERGEFIELD`
//! fields, 预览结果 record by record, 合并到新文档 (a .docx opened as a tab).

use super::WriterView;
use crate::settings::tr;
use gpui::*;
use pureoffice_core::mail_merge::{self, MergeData};
use std::path::{Path, PathBuf};

/// The data source the document is merging with (view state: Word keeps
/// a link in settings.xml, we ask again after reopening).
#[derive(Clone, Debug)]
pub struct Merge {
    pub data: MergeData,
    pub record: usize,
    pub preview: bool,
}

/// Rows from a CSV / TSV file or the first sheet of a workbook.
pub fn load_source(path: &Path) -> Result<MergeData, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let kind = pureoffice_opc::sniff(&bytes, &ext);
    let data = if kind.family() == Some(pureoffice_opc::Family::Sheet) && !matches!(ext.as_str(), "csv" | "tsv" | "txt") {
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("data");
        let book = pureoffice_sheet::Workbook::open(&bytes, kind, name).map_err(|e| e.to_string())?;
        MergeData::from_rows(book.rows(0))
    } else { MergeData::from_csv_bytes(&bytes) };
    data.ok_or_else(|| tr("数据源里没有记录", "The data source has no records").to_string())
}

impl WriterView {
    /// 选择收件人 › 使用现有列表…
    pub fn pick_merge_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = crate::devtools::take_pick().and_then(|p| p.into_iter().next()) { self.use_merge_source(&p, cx); return; }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("选择数据源", "Choose data source").into()), extensions: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await && let Some(p) = paths.into_iter().next() {
                this.update(cx, |v, cx| v.use_merge_source(&p, cx)).ok();
            }
        }).detach();
    }

    pub fn use_merge_source(&mut self, path: &Path, cx: &mut Context<Self>) {
        match load_source(path) {
            Ok(data) => {
                let n = data.rows.len();
                self.merge = Some(Merge { data, record: 0, preview: false });
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.toast(&crate::localized_format!("已连接数据源 {}：{} 条记录", "Data source {} connected: {} records", name, n));
            }
            Err(e) => self.toast(&crate::localized_format!("无法读取数据源：{}", "Could not read the data source: {}", e)),
        }
        cx.notify();
    }

    /// 插入合并域: a `MERGEFIELD` at the caret, showing «name» (or the
    /// current record's value while previewing).
    pub fn insert_merge_field(&mut self, name: &str, cx: &mut Context<Self>) {
        let shown = match &self.merge { Some(m) if m.preview => m.data.value(m.record, name).unwrap_or_default().to_string(), _ => mail_merge::placeholder(name) };
        if self.core.insert_field(&mail_merge::merge_code(name), &shown) { self.changed(cx); } else if !self.show_track_error(cx) { self.toast(tr("这里不能插入域", "A field cannot go here")); cx.notify(); }
    }

    /// Rewrite the merge fields' results for the preview state.
    fn apply_merge_preview(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.merge.clone() else { return };
        let record = m.preview.then_some(m.record);
        if self.core.update_fields(|_, code| mail_merge::field_value(&m.data, record, code)) > 0 { self.changed(cx); } else { self.show_track_error(cx); cx.notify(); }
    }

    pub fn toggle_merge_preview(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.merge.as_mut() else { self.toast(tr("请先选择数据源", "Choose a data source first")); cx.notify(); return };
        m.preview = !m.preview;
        self.apply_merge_preview(cx);
    }

    /// 上一条 / 下一条 (and 首条 / 尾条 with a large step).
    pub fn merge_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(m) = self.merge.as_mut() else { return };
        let last = m.data.rows.len().saturating_sub(1);
        let next = (m.record as isize + delta).clamp(0, last as isize) as usize;
        if next == m.record { return; }
        m.record = next;
        if !m.preview { m.preview = true; }
        self.apply_merge_preview(cx);
    }

    pub fn merge_label(&self) -> String {
        self.merge.as_ref().map_or_else(String::new, |m| format!("{} / {}", m.record + 1, m.data.rows.len()))
    }

    /// The merged document's DOCX bytes (all records).
    pub fn merged_docx(&self) -> Option<Result<Vec<u8>, String>> {
        let m = self.merge.as_ref()?;
        let doc = mail_merge::merge(&self.core.doc, &m.data, 0..m.data.rows.len());
        Some(self.generated_docx(&doc))
    }

    /// A generated document (合并结果, 比较结果) as DOCX: pictures come from the
    /// app's media folder, as when saving; one that can't be found refuses.
    pub(super) fn generated_docx(&self, doc: &crate::model::Document) -> Result<Vec<u8>, String> {
        let root = super::docview::media_root();
        let out = pureoffice_core::docx::export(doc, &pureoffice_core::docx::Options { library_root: Some(&root), page: Some(self.page_setup()), ..Default::default() });
        if out.missing > 0 { return Err(crate::localized_format!("{} 张图片找不到，未保存", "{} pictures could not be found; nothing was saved", out.missing)); }
        Ok(out.bytes)
    }

    /// 完成并合并 › 编辑单个文档: save the merged document, then open it as
    /// a tab of the shell.
    pub fn finish_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.merge.is_none() { self.toast(tr("请先选择数据源", "Choose a data source first")); cx.notify(); return; }
        if !self.core.fields().iter().any(|(_, _, code)| mail_merge::merge_name(code).is_some()) { self.toast(tr("文档里还没有合并域", "The document has no merge fields yet")); cx.notify(); return; }
        let name = format!("{}-{}.docx", self.document_title().replace(['/', ':', '\\'], "_"), tr("合并", "merged"));
        let picked = crate::transfer::save_path(&name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picked.await else { return };
            this.update_in(cx, |v, window, cx| v.write_merged(path, window, cx)).ok();
        }).detach();
    }

    fn write_merged(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match self.merged_docx() {
            Some(Ok(bytes)) => self.write_and_open(path, bytes, window, cx),
            Some(Err(e)) => { self.toast(&e); cx.notify(); }
            None => {}
        }
    }

    /// A generated document (合并结果, 比较结果) written to `path`, then
    /// opened as a tab of the shell (a toast when the view stands alone).
    pub(super) fn write_and_open(&mut self, path: PathBuf, bytes: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = std::fs::write(&path, bytes) { self.toast(&crate::localized_format!("无法保存：{}", "Could not save: {}", e)); cx.notify(); return; }
        if let Some(Some(office)) = window.root::<crate::office::OfficeWindow>() {
            // The shell looks at every tab, this one included: only once this update is over.
            window.defer(cx, move |window, cx| office.update(cx, |o, cx| o.open_path(path, window, cx)));
        } else {
            self.toast(&crate::localized_format!("已保存到 {}", "Saved to {}", path.display()));
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WriterView;
    use crate::model::{Block, Document};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn merge_source_fields_preview_and_new_document(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text("您好，")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    /// The shell asks every tab for its path when it opens a file: 合并到新文档 and
    /// 比较文档 save from inside a tab, which is being updated at that moment.
    #[gpui::test]
    fn a_generated_document_opens_in_the_shell_it_was_made_in(cx: &mut TestAppContext) {
        let _settings = crate::settings::test_preferences_guard();
        let dir = std::env::temp_dir().join(format!("pureoffice-merge-open-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (csv, original) = (dir.join("名单.csv"), dir.join("原文.docx"));
        std::fs::write(&csv, "姓名\n张三\n李四\n").unwrap();
        std::fs::write(&original, pureoffice_core::docx::export(&Document { blocks: vec![Block::text("您好")], ..Default::default() }, &Default::default()).bytes).unwrap();
        let (office, cx) = cx.add_window_view(crate::office::OfficeWindow::new);
        cx.update(|window, app| { office.update(app, |o, cx| o.new_doc(window, cx)); window.draw(app).clear(); });
        let writer = cx.update(|_, app| office.read(app).active_writer_for_test());
        let (merged, compared) = (dir.join("合并.docx"), dir.join("比较.docx"));
        writer.update_in(cx, |v, window, cx| {
            v.use_merge_source(&csv, cx);
            v.insert_merge_field("姓名", cx);
            v.write_merged(merged.clone(), window, cx);
        });
        let shown = |office: &gpui::Entity<crate::office::OfficeWindow>, cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, app| { window.draw(app).clear(); let v = office.read(app).active_writer_for_test(); let v = v.read(app); (v.path.clone(), v.core.doc.blocks.iter().map(|b| b.text.text.clone()).filter(|t| !t.is_empty()).collect::<Vec<_>>()) })
        };
        assert_eq!(shown(&office, cx), (Some(merged), vec!["张三".to_string(), "李四".into()]));
        // From the merged document, which has no fields left.
        let result = cx.update(|_, app| office.read(app).active_writer_for_test());
        result.update_in(cx, |v, window, cx| { let r = v.compare_with(&original).unwrap(); v.save_comparison(&r, compared.clone(), window, cx); });
        assert_eq!(shown(&office, cx).0, Some(compared));
        // And from the main document, whose field is new against the original.
        let compared = dir.join("比较域.docx");
        writer.update_in(cx, |v, window, cx| { let r = v.compare_with(&original).unwrap(); v.save_comparison(&r, compared.clone(), window, cx); });
        assert_eq!(shown(&office, cx).0, Some(compared));
        let result = cx.update(|_, app| office.read(app).active_writer_for_test());
        result.read_with(cx, |v, _| assert!(v.core.doc.blocks.iter().flat_map(|b| b.text.spans()).any(|(_, m)| m.field().is_some() && m.tracked.is_some())));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let dir = std::env::temp_dir().join(format!("pureoffice-merge-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // A workbook source (the first sheet).
        let mut book = pureoffice_sheet::Workbook::new("名单");
        book.fill(0, &[vec!["姓名".into(), "城市".into()], vec!["张三".into(), "北京".into()], vec!["李四".into(), "上海".into()]]).unwrap();
        let xlsx = dir.join("名单.xlsx");
        std::fs::write(&xlsx, book.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();
        v.use_merge_source(&xlsx, cx);
        assert_eq!(v.merge.as_ref().unwrap().data.headers, ["姓名", "城市"]);
        let csv = dir.join("名单.csv");
        std::fs::write(&csv, "姓名,城市\n张三,北京\n李四,上海\n").unwrap();
        v.use_merge_source(&csv, cx);
        assert_eq!(v.merge.as_ref().unwrap().data.rows.len(), 2);
        let id = v.core.doc.blocks[0].id;
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, v.core.len_of(id)));
        v.insert_merge_field("姓名", cx);
        assert_eq!(v.core.doc.blocks[0].text.text, "您好，«姓名»");
        v.toggle_merge_preview(cx);
        assert_eq!(v.core.doc.blocks[0].text.text, "您好，张三");
        // The caret right after the field stays there when the name got shorter.
        assert_eq!(v.core.sel.head.offset, "您好，张三".len());
        v.merge_step(1, cx);
        assert_eq!((v.core.doc.blocks[0].text.text.as_str(), v.merge_label().as_str()), ("您好，李四", "2 / 2"));
        v.merge_step(1, cx);
        assert_eq!(v.merge_label(), "2 / 2");
        v.toggle_merge_preview(cx);
        assert_eq!(v.core.doc.blocks[0].text.text, "您好，«姓名»");
        // 合并到新文档: a scripted save path, two records with a page break.
        let out = dir.join("合并.docx");
        v.write_merged(out.clone(), window, cx);
        let merged = pureoffice_core::docx::import(&std::fs::read(&out).unwrap(), &Default::default()).unwrap().doc;
        let text: Vec<_> = merged.blocks.iter().map(|b| b.text.text.clone()).filter(|t| !t.is_empty()).collect();
        assert_eq!(text, ["您好，张三", "您好，李四"]);
        let ribbon: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        for id in ["rb-mm-source", "rb-mm-field", "rb-mm-preview", "rb-mm-prev", "rb-mm-next", "rb-mm-finish"] { assert!(ribbon.contains(&id), "{id}"); }
        std::fs::remove_dir_all(&dir).ok();
    }
}
