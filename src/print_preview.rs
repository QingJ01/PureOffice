//! 打印预览: a modal sheet over the office window that renders the active
//! component's PDF bytes with the existing `PdfView` (no new renderer) — a
//! dark top bar (title + 打印 + 关闭) then a continuous strip of pages.
//!
//! Opened by `OfficeWindow::open_print_preview` on `DocCommand::Print` (⌘P,
//! app menu, Backstage). The bytes are snapshotted at open so the preview
//! doesn't mutate with later edits; 打印 sends the same snapshot through the
//! real print pipeline (`printing::print_pdf`: PDFKit's
//! `printOperationForPrintInfo:` on macOS, the system viewer elsewhere).

use gpui::*;
use std::sync::Arc;

use crate::office::OfficeWindow;
use crate::theme::{self, c, craft};
use crate::ui::icon;

/// One open print preview: the `PdfView` that draws it and a snapshot of
/// the bytes for the 打印 button (the view's own copy may differ once page
/// operations land inside the preview).
pub struct PrintPreview {
    pub view: Entity<crate::pdfview::PdfView>,
    bytes: Arc<Vec<u8>>,
    title: String,
}

impl PrintPreview {
    pub fn new(view: Entity<crate::pdfview::PdfView>, bytes: Vec<u8>, title: String) -> Self {
        PrintPreview { view, bytes: Arc::new(bytes), title }
    }

    /// What 打印 sends: the byte snapshot + job title.
    pub fn job(&self) -> (Arc<Vec<u8>>, String) {
        (self.bytes.clone(), self.title.clone())
    }

    /// The label in the top bar.
    pub fn title(&self) -> &str {
        &self.title
    }
}

/// The overlay card `OfficeWindow` draws over the whole window while a
/// preview is open — `view` draws the page strip, `title` labels it.
pub fn card(view: Entity<crate::pdfview::PdfView>, title: &str, cx: &mut Context<OfficeWindow>) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .bg(rgb(0x101010))
        .child(
            div()
                .h(px(48.))
                .w_full()
                .px(px(16.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icon("print", 14., rgb(0xd4d4d4).into()))
                .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(gpui::white()).child(title.to_string()))
                .child(
                    div()
                        .id("pp-print")
                        .h(px(30.))
                        .px(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(c(craft::B500))
                        .text_color(gpui::white())
                        .text_size(px(13.))
                        .on_click(cx.listener(|w, _, window, cx| w.print_preview_job(window, cx)))
                        .child(crate::settings::tr("打印", "Print")),
                )
                .child(
                    div()
                        .id("pp-close")
                        .h(px(30.))
                        .px(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(theme::rgbaf(0xff, 0xff, 0xff, 0.12))
                        .hover(|d| d.bg(theme::rgbaf(0xff, 0xff, 0xff, 0.2)))
                        .text_color(gpui::white())
                        .text_size(px(13.))
                        .on_click(cx.listener(|w, _, window, cx| w.close_print_preview(window, cx)))
                        .child(crate::settings::tr("关闭", "Close")),
                ),
        )
        .child(div().flex_1().min_h_0().child(view))
        .into_any_element()
}

/// Write `bytes` to a temp PDF and hand it to `printing::print_pdf`
/// (PDFKit on macOS → the system print panel). Runs off the UI thread.
pub async fn print_bytes(bytes: Arc<Vec<u8>>, title: String, parent: usize, cx: &mut AsyncApp) -> Result<(), String> {
    let snapshot = cx
        .background_executor()
        .spawn(async move { PrintSnapshot::new(&bytes).map_err(|e|e.to_string()) })
        .await?;
    crate::printing::print_pdf(snapshot.path(), title, parent, cx).await
}

struct PrintSnapshot(std::path::PathBuf);
impl PrintSnapshot {
    fn new(bytes:&[u8]) -> std::io::Result<Self> {
        let dir=std::env::temp_dir().join(format!("pureoffice-print-{}",uuid::Uuid::new_v4()));
        let mut builder=std::fs::DirBuilder::new();
        #[cfg(unix)] { use std::os::unix::fs::DirBuilderExt; builder.mode(0o700); }
        builder.create(&dir)?; let snapshot=Self(dir);
        std::fs::write(snapshot.path(),bytes)?;
        Ok(snapshot)
    }
    fn path(&self) -> std::path::PathBuf { self.0.join("snapshot.pdf") }
}
impl Drop for PrintSnapshot { fn drop(&mut self) { let _=std::fs::remove_file(self.path()); let _=std::fs::remove_dir(&self.0); } }

#[cfg(test)]
mod tests {
    use super::PrintSnapshot;
    #[test]
    fn print_snapshots_are_private_distinct_and_cleaned_up() {
        let a=PrintSnapshot::new(b"first").unwrap(); let b=PrintSnapshot::new(b"second").unwrap();
        let path=a.path(); assert_ne!(path,b.path()); assert_eq!(std::fs::read(&path).unwrap(),b"first");
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&a.0).unwrap().permissions().mode()&0o777,0o700); }
        drop(a); assert!(!path.exists()); assert_eq!(std::fs::read(b.path()).unwrap(),b"second");
    }
}
