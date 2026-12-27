//! Interim document view for the office shell. It draws an A4-ish page on
//! the grey canvas (the writer milestone replaces it with
//! `writer::WriterView`); the shell itself does not change.

use super::{DocCommand, DocOpen, DocView, DocViewEvent};
use crate::theme::{Theme, c};
use crate::ui::ui_text;
use gpui::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What the stub's save/.bak files contain.
#[derive(Serialize, Deserialize)]
struct Snapshot {
    title: String,
    text: String,
    path: Option<PathBuf>,
}

/// The placeholder `DocView`: a fake page with a title and some body text.
pub struct StubDoc {
    focus: FocusHandle,
    title: String,
    path: Option<PathBuf>,
    text: String,
    dirty: bool,
    saved: bool,
    zoom: u32,
    scroll: ScrollHandle,
}

impl StubDoc {
    fn kind(path: Option<&PathBuf>) -> &'static str {
        match path
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .unwrap_or("")
        {
            "docx" => "DOCX",
            "xml" | "docxxml" => "DocxXML",
            "md" => "Markdown",
            "txt" => "纯文本",
            _ => "DOCX",
        }
    }

    fn file_title(path: &std::path::Path) -> String {
        path.file_stem().and_then(|s| s.to_str()).unwrap_or("文档").to_string()
    }

    fn snapshot(&self) -> Vec<u8> {
        serde_json::to_vec(&Snapshot { title: self.title.clone(), text: self.text.clone(), path: self.path.clone() }).unwrap_or_default()
    }

    fn finish_save(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match std::fs::write(&path, &self.text) {
            Ok(()) => {
                self.path = Some(path);
                self.dirty = false;
                self.saved = true;
                cx.emit(DocViewEvent::Saved);
            }
            Err(_) => self.dirty = true,
        }
        cx.notify();
    }
}

impl EventEmitter<DocViewEvent> for StubDoc {}

impl DocView for StubDoc {
    const FAMILY: pureoffice_opc::Family = pureoffice_opc::Family::Writer;
    fn open(open: &DocOpen, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (title, path, text) = match open {
            DocOpen::Blank | DocOpen::New(_) => (crate::settings::tr("文字文稿1", "Document 1").to_string(), None, String::new()),
            DocOpen::Template { name, xml, .. } => {
                let _ = xml;
                (name.to_string(), None, String::new())
            }
            DocOpen::File(p) => {
                let text = std::fs::read_to_string(p).unwrap_or_default();
                (Self::file_title(p), Some(p.clone()), text)
            }
            DocOpen::DecryptedFile { path, bytes, .. } => (Self::file_title(path), Some(path.clone()), String::from_utf8_lossy(bytes).into_owned()),
            DocOpen::PreparedZip { path, bytes, .. } => (Self::file_title(path), Some(path.clone()), String::from_utf8_lossy(bytes).into_owned()),
            DocOpen::Backup(meta, bytes) => {
                let snap: Snapshot = serde_json::from_slice(bytes).unwrap_or(Snapshot { title: meta.title.clone(), text: String::new(), path: meta.path.clone() });
                (snap.title, snap.path, snap.text)
            }
            DocOpen::Preview { .. } => (crate::settings::tr("文字文稿1", "Document 1").to_string(), None, String::new()),
        };
        StubDoc { focus: cx.focus_handle(), title, path, text, dirty: false, saved: false, zoom: 100, scroll: ScrollHandle::new() }
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.title.clone().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        self.dirty
    }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !as_copy && let Some(path) = self.path.clone() {
            return self.finish_save(path, cx);
        }
        let name = format!("{}.docx", self.title.replace(['/', ':', '\\'], "_"));
        let dir = dirs::home_dir().unwrap_or_else(|| dirs::download_dir().unwrap_or_default());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                this.update_in(cx, |doc, _window, cx| doc.finish_save(path, cx)).ok();
            }
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, _window: &mut Window, cx: &mut Context<Self>) {
        match command {
            DocCommand::ZoomIn => self.zoom = (self.zoom + 10).min(400),
            DocCommand::ZoomOut => self.zoom = self.zoom.saturating_sub(10).max(50),
            DocCommand::ZoomReset | DocCommand::ZoomPageWidth => self.zoom = 100,
            _ => {}
        }
        cx.notify();
    }

    fn backup_snapshot(&self, _cx: &App) -> Option<super::Snapshot> {
        let bytes = self.snapshot();
        Some(Box::new(move || Some(bytes)))
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        Self::kind(self.path.as_ref())
    }

    fn word_count(&self, _cx: &App) -> usize {
        // CJK counts per character, latin per word — close enough for a stub.
        self.text.chars().filter(|ch| !ch.is_whitespace()).count()
    }

    fn save_state(&self, _cx: &App) -> SharedString {
        if self.dirty {
            crate::settings::tr("有未保存的修改", "Unsaved changes").into()
        } else if self.saved || self.path.is_some() {
            crate::settings::tr("已保存", "Saved").into()
        } else {
            crate::settings::tr("尚未保存为文件", "Not saved to a file yet").into()
        }
    }

    fn zoom_pct(&self, _cx: &App) -> u32 {
        self.zoom
    }
}

impl Focusable for StubDoc {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for StubDoc {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.zoom as f32 / 100.;
        // A4 at 96dpi is 794 × 1123 px; scaled by the zoom percentage.
        let (w, h) = (794. * scale, 1123. * scale);
        let line = c(0xd9d9d9);
        // The page placeholder is paper: it stays light even when the app
        // is dark, same scope as the writer canvas (writer/mod.rs).
        crate::theme::light(|| div()
            .size_full()
            .bg(c(0xefefef))
            .track_focus(&self.focus)
            .child(
                div()
                    .id("stub-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .justify_center()
                    .pt(px(32.))
                    .pb(px(64.))
                    .child(
                        div()
                            .w(px(w))
                            .h(px(h))
                            .bg(c(0xffffff))
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .p(px(96. * scale))
                            .gap(px(12. * scale))
                            .child(
                                div()
                                    .text_size(px(22. * scale))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::text())
                                    .child(ui_text(self.title.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(12. * scale))
                                    .text_color(c(0x999999))
                                    .child(ui_text(if self.text.is_empty() {
                                        crate::settings::tr("（文档视图占位：等待 writer::WriterView）", "(document view placeholder: waiting for writer::WriterView)").to_string()
                                    } else {
                                        self.text.chars().take(400).collect()
                                    })),
                            )
                            .children((0..10).map(|i| {
                                div()
                                    .w(px(if i % 4 == 2 { 420. } else { 560. } * scale))
                                    .h(px(4. * scale))
                                    .rounded(px(2.))
                                    .bg(line)
                            })),
                    ),
            ))
    }
}
