//! Extract + reorder round-trips: `update` with a `gone` set produces a
//! smaller doc whose kept pages read back unchanged, and `reorder` rewrites
//! the root /Kids so pages come back in a new order — rejecting anything
//! that isn't a flat page tree.
use pureoffice_pdf::Pdf;
use std::collections::HashSet;

/// A 3-page flat-tree document; page i draws `marker` plus its index.
fn three() -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [4 0 R 5 0 R 6 0 R] /Count 3 >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    for i in 0..3 {
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", 7 + i).into_bytes());
    }
    for m in ["one", "two", "three"] {
        objs.push(format!("<< /Length {} >>\nstream\nBT /F1 24 Tf 72 720 Td ({}) Tj ET\nendstream", 28 + m.len(), m).into_bytes());
    }
    let mut out: Vec<u8> = b"%PDF-1.4\n".to_vec();
    let mut offs = vec![];
    for (i, body) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offs {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

#[test]
fn extract_keeps_only_wanted_pages() {
    let p = Pdf::open(three()).unwrap();
    let gone: HashSet<usize> = [0, 2].into_iter().collect();
    let out = p.update(&[], &gone).expect("extract via update");
    let e = Pdf::open(out).unwrap();
    assert_eq!(e.len(), 1);
    assert_eq!(e.text(0).trim(), "two");
}

#[test]
fn reorder_permutation_round_trips() {
    let p = Pdf::open(three()).unwrap();
    let out = p.reorder(&[2, 0, 1]).expect("reorder");
    let r = Pdf::open(out).unwrap();
    assert_eq!(r.len(), 3);
    assert_eq!(r.text(0).trim(), "three");
    assert_eq!(r.text(1).trim(), "one");
    assert_eq!(r.text(2).trim(), "two");
    // Identity is a byte-for-byte no-op.
    assert_eq!(r.reorder(&[0, 1, 2]).unwrap(), r.bytes().to_vec());
}

#[test]
fn reorder_rejects_bad_permutations() {
    let p = Pdf::open(three()).unwrap();
    assert!(p.reorder(&[0, 1]).is_none());
    assert!(p.reorder(&[0, 1, 1]).is_none());
    assert!(p.reorder(&[0, 1, 9]).is_none());
}

#[test]
fn reorder_rejects_nested_page_tree() {
    // A two-level tree: the root /Kids are another /Pages node and a page.
    let objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Pages /Parent 2 0 R /Kids [5 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_vec(),
        b"<< /Type /Page /Parent 3 0 R /MediaBox [0 0 612 792] >>".to_vec(),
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
    out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n".as_ref());
    for off in offs {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    let p = Pdf::open(out).expect("nested doc opens");
    assert_eq!(p.len(), 2);
    assert!(p.reorder(&[1, 0]).is_none());
}

#[test]
fn reorder_after_update_tail() {
    // Reorder works on files that already carry an incremental tail.
    let p = Pdf::open(three()).unwrap();
    let gone: HashSet<usize> = [0].into_iter().collect();
    let out = p.update(&[], &gone).unwrap();
    let p = Pdf::open(out).unwrap();
    let out = p.reorder(&[1, 0]).expect("reorder after delete");
    let r = Pdf::open(out).unwrap();
    assert_eq!(r.text(0).trim(), "three");
    assert_eq!(r.text(1).trim(), "two");
}
