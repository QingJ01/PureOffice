//! 读回 .docx：用 core 自己的读入器检查能否重新打开导出的文件。
use pureoffice_core::docx;

fn main() {
    let path = std::env::args().nth(1).expect("docx path");
    let bytes = std::fs::read(&path).expect("read");
    let root = std::path::PathBuf::from(std::env::args().nth(2).unwrap_or_else(|| "/tmp/po-verify4/lib".into()));
    std::fs::create_dir_all(&root).ok();
    match docx::import(&bytes, &docx::ImportOptions { library_root: Some(&root), ..Default::default() }) {
        Ok(r) => {
            println!("ok blocks={} comments={} warnings={:?}", r.doc.blocks.len(), r.doc.comments.len(), r.warnings);
            println!("title={:?}", r.doc.title.text);
            println!("text_head={:?}", r.doc.plain_text().chars().take(80).collect::<String>());
        }
        Err(e) => println!("import error: {e}"),
    }
}
