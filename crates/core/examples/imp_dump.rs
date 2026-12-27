fn show(b: &pureoffice_core::model::Block, d: usize) {
    let t: String = b.text.text.chars().take(50).collect();
    println!("{}{:?} | {t:?}", "  ".repeat(d), b.kind);
    for c in &b.children { show(c, d + 1); }
}
fn main() {
    let path = std::env::args().nth(1).unwrap_or("../docs/artifacts/m3-sample.docx".into());
    let bytes = std::fs::read(path).unwrap();
    let out = pureoffice_core::docx::import(&bytes, &pureoffice_core::docx::ImportOptions { library_root: Some(std::path::Path::new("/tmp/wordlib")), ..Default::default() }).unwrap();
    println!("title={:?} warnings={:?} missing={}", out.doc.title.text, out.warnings, out.missing);
    for b in &out.doc.blocks {
        if let pureoffice_core::model::BlockKind::Table(t) = &b.kind {
            println!("table {}x{} hdr={}", t.rows.len(), t.ncols(), t.header_rows);
            for (r, row) in t.rows.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    let text: Vec<_> = cell.blocks.iter().map(|b| b.text.text.clone()).collect();
                    println!("  ({r},{c}) span={}x{} covered={} {text:?}", cell.colspan, cell.rowspan, cell.is_covered());
                }
            }
        } else { show(b, 0); }
    }
}
