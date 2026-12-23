//! 打印预览: a modal sheet over the office window that renders the active
//! component's PDF bytes with the existing `PdfView` (no new renderer) — a
//! Fluent top bar (返回 + title + 打印) then a continuous strip of pages.
//!
//! Opened by `OfficeWindow::open_print_preview` on `DocCommand::Print` (⌘P,
//! app menu, Backstage). The bytes are snapshotted at open so the preview
//! doesn't mutate with later edits; 打印 sends the same snapshot through the
//! real print pipeline (`printing::print_pdf`: PDFKit's
//! `printOperationForPrintInfo:` on macOS, the system viewer elsewhere).

use gpui::*;
use std::sync::Arc;

use crate::fluent;
use crate::office::OfficeWindow;
use crate::ui::TitleBarExt;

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

/// The overlay `OfficeWindow` draws over the whole window while a preview
/// is open: a Fluent top bar (返回, title, 打印) over the page strip.
pub fn card(view: Entity<crate::pdfview::PdfView>, title: &str, cx: &mut Context<OfficeWindow>) -> AnyElement {
    let tr = crate::settings::tr;
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .bg(fluent::window_bg())
        .text_color(fluent::text())
        .child(
            div()
                .h(px(52.))
                .w_full()
                .flex_none()
                // The bar spans the window top: clear the traffic lights and
                // drag the window like the shell title bar does.
                .pl(px(crate::office::TRAFFIC_GAP.max(12.)))
                .pr(px(12.))
                .title_bar()
                .flex()
                .items_center()
                .gap(px(8.))
                .bg(fluent::surface())
                .border_b_1()
                .border_color(fluent::divider())
                .child(crate::fd::subtle("pp-close", "arrow_undo", tr("返回", "Back")).debug_selector(|| "pp-close".into()).no_drag().on_click(cx.listener(|w, _, window, cx| w.close_print_preview(window, cx))))
                .child(div().w(px(1.)).h(px(20.)).bg(fluent::divider()))
                .child(fluent::icon("print", 18., fluent::text_secondary()))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(format!("{}  ·  {}", tr("打印预览", "Print preview"), title)))
                .child(crate::fd::primary("pp-print", tr("打印…", "Print…"), pureoffice_opc::Family::Writer).no_drag().on_click(cx.listener(|w, _, window, cx| w.print_preview_job(window, cx)))),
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
        let builder=std::fs::DirBuilder::new();
        #[cfg(unix)] let builder={ use std::os::unix::fs::DirBuilderExt; let mut b=builder; b.mode(0o700); b };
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
