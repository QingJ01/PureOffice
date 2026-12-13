//! Scanned PDFs: image-only pages gain searchable text through OCR, and
//! already-OCRed scans keep their invisible text layer selectable.
use pureoffice_pdf::Pdf;

/// The smallest text page hayro accepts, with its glyphs in invisible
/// rendering mode (PDF `3 Tr`), as produced by OCRed-scan exporters.
fn invisible_text_doc(marker: &str) -> Vec<u8> {
    let objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        format!("<< /Length {} >>\nstream\nBT /F1 24 Tf 3 Tr 72 720 Td ({}) Tj ET\nendstream", 31 + marker.len(), marker).into_bytes(),
    ];
    let mut out: Vec<u8> = b"%PDF-1.4\n".to_vec();
    let mut offs = vec![];
    for (i, body) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for off in offs {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

#[test]
fn invisible_ocr_layer_is_searchable() {
    let pdf = Pdf::open(invisible_text_doc("hidden scan text")).unwrap();
    assert_eq!(pdf.text(0).trim(), "hidden scan text");
    assert_eq!(pdf.search("scan").len(), 1);
}

#[test]
fn image_only_scan_text_is_recognized() {
    let pdf = Pdf::open(include_bytes!("scan-ocr.pdf").to_vec()).unwrap();
    assert!(pdf.render(0, 1.).is_some());
    let text = pdf.text(0);
    assert!(text.contains("Scan OCR hello world"), "OCR text: {text:?}");
    assert!(text.contains("Second line 12345"), "OCR text: {text:?}");
    assert!(pdf.search("hello").iter().any(|h| h.page == 0));
}

#[test]
fn image_only_scan_chinese_text_is_recognized() {
    let pdf = Pdf::open(include_bytes!("scan-ocr-zh.pdf").to_vec()).unwrap();
    let text = pdf.text(0);
    assert!(text.contains("扫描件文字识别"), "OCR text: {text:?}");
    assert!(text.contains("中英 mixed 12345"), "OCR text: {text:?}");
    let hits = pdf.search("文字");
    assert!(hits.iter().any(|h| h.page == 0), "hits: {hits:?}");
    assert!(hits[0].rects.iter().all(|r| r.2 > 0. && r.3 > 0.), "hit geometry: {hits:?}");
}
