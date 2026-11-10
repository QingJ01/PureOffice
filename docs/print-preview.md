# 打印预览（⌘P）

`DocView::pdf_bytes()` 把各组件导出成 PDF 字节，`src/print_preview.rs`
的 `PrintPreview` overlay 复用 `PdfView` 把它们渲染成一整条连续页条——
不做新渲染器。顶栏是「打印」「关闭」。

## 入口

- **⌘P**（应用菜单「打印…」、Backstage 的打印项）：`command_active` 拦截
  `DocCommand::Print` → `open_print_preview`，全组件统一走这条路。
- **Ribbon 各组件「打印」组的「打印预览」**：emit `DocViewEvent::PrintPreview`，
  `DocHandle::subscribe` 转给同一个 `open_print_preview`。

## `pdf_bytes()`

- 文字：`writer::pdf::to_pdf_doc`（先 `repaginate`）。
- 表格 / 演示：`export_pdf::{sheet_doc, slides_doc}`。
- PDF：`pdf.bytes()`，若已有高亮/旋转/删页则先 `update` 出增量字节。
- 结果一律 `pureoffice_core::pdf::render`（Quartz / krilla 同一条导出管线）。

## 打开 / 关闭

- `DocOpen::Preview { title, bytes }` → `PdfView::open`（`preview` flag：
  无缩略图栏、无 ribbon）；字节快照存进 `PrintPreview.bytes` 供「打印」用。
- Esc（preview `PdfView` 里）发 `DocViewEvent::Cancel`；「关闭」按钮直接清。
  两条路都把焦点还回 shell（strip 的 FocusHandle 随实体销毁）。

## 打印

`print_preview_job` → `print_bytes` → `printing::print_pdf`：字节先落临时
`preview-<pid>.pdf`，macOS 走 PDFKit `printOperationForPrintInfo:` 出系统
面板；其他平台暂不支持。**harness 不点「打印」**——面板是原生的。

## 证据

`tools/harness/run.py /tmp/print-prev.txt`，`screenshots/print-{writer,sheet,slides,pdf}.png`
（`pp-6-closed` 证明 Esc 回到文档 tab）。`scripts/check.sh` 绿。
