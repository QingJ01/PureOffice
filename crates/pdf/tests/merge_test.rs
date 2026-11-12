//! Merge round-trip: two single-page PDFs merge into a two-page file that
//! hayro reopens with both pages' geometry and text intact, and one more
//! merge lands after an `update` (incremental tail) without losing anything.
use pureoffice_pdf::Pdf;

/// The smallest text page hayro accepts: catalog, one-page tree, one content
/// stream, one builtin font. `marker` is drawn at 72,720.
fn doc(marker: &str) -> Vec<u8> {
    let objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        format!("<< /Length {} >>\nstream\nBT /F1 24 Tf 72 720 Td ({}) Tj ET\nendstream", 28 + marker.len(), marker).into_bytes(),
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
fn merge_two_files() {
    let a = Pdf::open(doc("hello world")).unwrap();
    let b = doc("second file");
    let merged = a.merge(&b).expect("merge");
    let m = Pdf::open(merged).expect("merged reopens");
    assert_eq!(m.len(), 2);
    assert_eq!(m.text(0).trim(), "hello world");
    assert_eq!(m.text(1).trim(), "second file");
    assert_eq!(m.pages[0], (612., 792.));
}

#[test]
fn merge_after_update() {
    let a = Pdf::open(doc("alpha")).unwrap();
    let rotated = a.update(&[(0, pureoffice_pdf::PageEdit { annots: vec![], rotate: Some(90), ..Default::default() })], &Default::default()).unwrap();
    let a2 = Pdf::open(rotated).unwrap();
    let merged = a2.merge(&doc("beta")).expect("merge over an incremental tail");
    let m = Pdf::open(merged).unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m.rotate(0), 90);
    assert_eq!(m.text(1).trim(), "beta");
}

#[test]
fn update_after_merge() {
    let merged = Pdf::open(doc("base")).unwrap().merge(&doc("added")).unwrap();
    let m = Pdf::open(merged).unwrap();
    // An edit on the merged file lands on top: rotate the appended page,
    // both pages keep their text.
    let out = m.update(&[(1, pureoffice_pdf::PageEdit { annots: vec![], rotate: Some(270), ..Default::default() })], &Default::default()).unwrap();
    let r = Pdf::open(out).unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r.rotate(1), 270);
    // Rotation lays the glyphs out differently; the chars are all there.
    assert_eq!(r.text(1).replace('\n', ""), "added");
}

#[test]
fn merge_rejects_garbage() {
    let a = Pdf::open(doc("x")).unwrap();
    assert!(a.merge(b"not a pdf").is_none());
    assert!(a.merge(b"").is_none());
}
