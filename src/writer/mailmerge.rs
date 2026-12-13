//! Writer mail-merge workflow: attach a local recipient table, insert visible
//! fields, preview text and write merged .docx output. Nothing is sent anywhere.

use super::WriterView;
use crate::settings::tr;
use gpui::*;
use pureoffice_core::mailmerge::{MergeError, RecipientList};
use std::path::{Path, PathBuf};

/// The attached recipient table, kept outside the document so picking another
/// source never edits the template.
pub(crate) struct MailMergeState {
    pub source_name: String,
    pub recipients: RecipientList,
}

fn merge_error(error: &MergeError) -> String {
    match error {
        MergeError::EmptySource => tr("收件人列表没有表头行", "The recipient list has no header row").to_string(),
        MergeError::EmptyHeader(col) => crate::localized_format!("收件人列表第 {} 列的表头为空", "Recipient-list column {} has an empty header", col + 1),
        MergeError::DuplicateHeader(name) => crate::localized_format!("收件人列表有重复字段「{}」", "The recipient list has duplicate field \"{}\"", name),
        MergeError::RowTooWide { row, .. } => crate::localized_format!("第 {} 行的值比表头多", "Row {} has more values than the header", row + 1),
        MergeError::NoRecipients => tr("收件人列表没有收件人行", "The recipient list has no recipient rows").to_string(),
        MergeError::NoSuchRecord(ix) => crate::localized_format!("收件人记录 {} 不存在", "Recipient record {} does not exist", ix + 1),
        MergeError::MissingFields(fields) => crate::localized_format!("收件人列表缺少合并域：{}", "The recipient list is missing merge fields: {}", fields.join(", ")),
        MergeError::InvalidFieldName(name) => crate::localized_format!("合并域名无效：{}", "Invalid merge-field name: {}", name),
    }
}

/// Read a local CSV/TSV/spreadsheet table as a recipient list. Sheet values
/// are the formatted values the user sees, so formulas and dates merge as shown.
fn read_recipients(path: &Path) -> Result<RecipientList, String> {
    let bytes = std::fs::read(path).map_err(|e| crate::localized_format!("无法读取收件人列表：{}", "Could not read the recipient list: {}", e))?;
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("recipients");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default();
    let kind = pureoffice_opc::sniff(&bytes, ext);
    if kind.family() != Some(pureoffice_opc::Family::Sheet) {
        return Err(tr("请选择 CSV、TSV 或电子表格文件", "Choose a CSV, TSV or spreadsheet file").to_string());
    }
    let book = pureoffice_sheet::Workbook::open(&bytes, kind, name).map_err(|e| crate::localized_format!("无法打开收件人列表：{}", "Could not open the recipient list: {}", e))?;
    RecipientList::from_rows(book.rows(0)).map_err(|e| merge_error(&e))
}

fn sanitize_file_part(s: &str) -> String {
    let out: String = s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '-' }).collect();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "recipient".into() } else { out.chars().take(48).collect() }
}

fn write_new(path: PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("merged").to_string();
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("docx").to_string();
    let mut path = path;
    for copy in 1..1000 {
        if copy > 1 { path.set_file_name(format!("{stem}-{copy}.{ext}")); }
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => return file.write_all(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no unused output file name"))
}

impl WriterView {
    /// 邮件 › 选择收件人: attach a local CSV/TSV/spreadsheet table.
    pub fn pick_mailmerge_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = crate::devtools::take_pick().and_then(|paths| paths.into_iter().next()) {
            self.load_mailmerge_source(&p, cx);
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择收件人列表", "Select Recipients").into()),
            extensions: Some(vec!["csv".into(), "tsv".into(), "xlsx".into(), "xlsm".into(), "xltx".into(), "xls".into(), "et".into(), "ods".into()]),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |v, _window, cx| v.load_mailmerge_source(&p, cx));
            }
        })
        .detach();
    }

    fn load_mailmerge_source(&mut self, path: &Path, cx: &mut Context<Self>) {
        match read_recipients(path) {
            Ok(recipients) => {
                let rows = recipients.len();
                let fields = recipients.headers.len();
                let source_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("recipients").to_string();
                self.mailmerge = Some(MailMergeState { source_name, recipients });
                self.toast(&crate::localized_format!("已选择收件人列表：{} 位收件人，{} 个字段", "Recipient list attached: {} recipients, {} fields", rows, fields));
            }
            Err(e) => self.toast(&e),
        }
        cx.notify();
    }

    /// 邮件 › 插入合并域. The field is plain visible text (`«姓名»`) with the
    /// caret's formatting; DOCX export turns it into a real MERGEFIELD.
    pub fn open_merge_field_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.mailmerge else {
            self.toast(tr("请先选择收件人列表", "Select a recipient list first"));
            cx.notify();
            return;
        };
        let headers = state.recipients.headers.clone();
        self.dialogs.update(cx, |d, cx| d.open_merge_field(headers, window, cx));
    }

    fn merge_ready(&self) -> Option<RecipientList> {
        let Some(state) = &self.mailmerge else {
            return None;
        };
        let mut missing = pureoffice_core::mailmerge::missing_fields(&self.core.doc, &state.recipients);
        missing.extend(pureoffice_core::mailmerge::missing_page_setup_fields(self.page_setup(), &state.recipients));
        missing.sort();
        missing.dedup();
        if !missing.is_empty() {
            return None;
        }
        Some(state.recipients.clone())
    }

    /// 邮件 › 预览结果: a safe plain-text preview; the template is never edited.
    pub fn open_merge_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recipients) = self.merge_ready() else {
            self.mailmerge_problem(cx);
            return;
        };
        let cap = recipients.len().min(100);
        let mut previews = Vec::with_capacity(cap);
        for ix in 0..cap {
            match pureoffice_core::mailmerge::preview_text(&self.core.doc, &recipients, ix) {
                Ok(text) => previews.push(text),
                Err(e) => {
                    self.toast(&merge_error(&e));
                    cx.notify();
                    return;
                }
            }
        }
        if recipients.len() > cap {
            self.toast(&crate::localized_format!("仅预览前 {} 条记录", "Previewing only the first {} records", cap));
        }
        self.dialogs.update(cx, |d, cx| d.open_merge_preview(previews, window, cx));
    }

    fn mailmerge_problem(&mut self, cx: &mut Context<Self>) {
        let message = if self.mailmerge.is_none() {
            tr("请先选择收件人列表", "Select a recipient list first").to_string()
        } else if let Some(state) = &self.mailmerge {
            let mut missing = pureoffice_core::mailmerge::missing_fields(&self.core.doc, &state.recipients);
            missing.extend(pureoffice_core::mailmerge::missing_page_setup_fields(self.page_setup(), &state.recipients));
            missing.sort();
            missing.dedup();
            if missing.is_empty() { tr("邮件合并尚未准备好", "The mail merge is not ready").to_string() } else { merge_error(&MergeError::MissingFields(missing)) }
        } else {
            tr("邮件合并尚未准备好", "The mail merge is not ready").to_string()
        };
        self.toast(&message);
        cx.notify();
    }

    /// 邮件 › 合并为单个文档: every recipient in its own next-page section.
    pub fn merge_to_single_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.merge_ready().is_none() {
            self.mailmerge_problem(cx);
            return;
        }
        let stem = crate::settings::display_title(&self.core.doc.title.text).replace(['/', ':', '\\'], "_");
        let rx = crate::transfer::save_path(&format!("{stem}-合并.docx"), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = rx.await {
                let _ = this.update_in(cx, |v, _window, cx| v.write_merge_single(path, cx));
            }
        })
        .detach();
    }

    fn export_merge_doc(&self, doc: &crate::model::Document, page: &crate::page::PageSetup) -> Result<Vec<u8>, String> {
        let root = super::docview::media_root();
        let toc = super::docview::docx_save_toc(doc, self.source_package.as_ref())?;
        let out = crate::docx::export_preserving(
            doc,
            &crate::docx::Options { library_root: Some(&root), sub_pages: &[], page: Some(page), toc },
            self.source_package.as_ref(),
            pureoffice_opc::FileKind::Docx,
        )?;
        if out.missing > 0 {
            return Err(crate::localized_format!("{} 个图片或附件未能嵌入", "{} images or attachments could not be embedded", out.missing));
        }
        Ok(out.bytes)
    }

    fn write_merge_single(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(recipients) = self.merge_ready() else {
            self.mailmerge_problem(cx);
            return;
        };
        let result = (|| {
            let (doc, page) = pureoffice_core::mailmerge::merge_combined_sections(&self.core.doc, &recipients, self.page_setup()).map_err(|e| merge_error(&e))?;
            self.export_merge_doc(&doc, &page)
        })();
        match result {
            Ok(bytes) => match std::fs::write(&path, bytes) {
                Ok(()) => self.toast(&crate::localized_format!("已生成合并文档：{}", "Merged document written: {}", path.display())),
                Err(e) => self.toast(&crate::localized_format!("写入合并文档失败：{}", "Could not write the merged document: {}", e)),
            },
            Err(e) => self.toast(&e),
        }
        cx.notify();
    }

    /// 邮件 › 合并为单独文档: one .docx per recipient in a chosen folder.
    pub fn merge_to_individual_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.merge_ready().is_none() {
            self.mailmerge_problem(cx);
            return;
        }
        if let Some(dir) = crate::devtools::take_pick().and_then(|paths| paths.into_iter().next()) {
            self.write_merge_individual(dir, cx);
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("选择合并文档输出文件夹", "Choose the output folder for merged documents").into()),
            extensions: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |v, _window, cx| v.write_merge_individual(dir, cx));
            }
        })
        .detach();
    }

    fn write_merge_individual(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(recipients) = self.merge_ready() else {
            self.mailmerge_problem(cx);
            return;
        };
        let mut written = 0usize;
        let mut first_error: Option<String> = None;
        for ix in 0..recipients.len() {
            let result = (|| {
                let doc = pureoffice_core::mailmerge::merge_document(&self.core.doc, &recipients, ix).map_err(|e| merge_error(&e))?;
                let page = pureoffice_core::mailmerge::merge_page_setup(self.page_setup(), &recipients, ix).map_err(|e| merge_error(&e))?;
                self.export_merge_doc(&doc, &page)
            })();
            match result {
                Ok(bytes) => {
                    let record = recipients.record(ix).ok();
                    let key = record.as_ref().and_then(|r| recipients.headers.first().and_then(|h| r.get(h))).map(String::as_str).unwrap_or("recipient");
                    let name = format!("{:03}-{}.docx", ix + 1, sanitize_file_part(key));
                    match write_new(dir.join(name), &bytes) {
                        Ok(()) => written += 1,
                        Err(e) => {
                            first_error = Some(e.to_string());
                            break;
                        }
                    }
                }
                Err(e) => {
                    first_error = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = first_error {
            self.toast(&crate::localized_format!("已生成 {} 个文档，随后失败：{}", "{} documents written, then failed: {}", written, e));
        } else {
            self.toast(&crate::localized_format!("已生成 {} 个合并文档", "{} merged documents written", written));
        }
        cx.notify();
    }
}

