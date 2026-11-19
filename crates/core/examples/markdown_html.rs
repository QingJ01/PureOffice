use anyhow::Context;
use std::path::{Path,PathBuf};

fn export_file(source_path:&Path,output_path:&Path)->anyhow::Result<()> {
    if pureoffice_core::store::same_path(source_path,output_path) {anyhow::bail!("HTML output cannot overwrite the Markdown source");}
    let bytes=std::fs::read(source_path)?;
    let source=std::str::from_utf8(&bytes)?;
    let title=source_path.file_stem().and_then(|name|name.to_str()).unwrap_or("Markdown");
    let html=pureoffice_core::markdown::export_html(source,title,Some(source_path));
    pureoffice_core::store::write_atomic(output_path,html.as_bytes())?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut args=std::env::args_os().skip(1);
    let source_path=PathBuf::from(args.next().context("usage: markdown_html <source.md> <output.html>")?);
    let output_path=PathBuf::from(args.next().context("usage: markdown_html <source.md> <output.html>")?);
    if args.next().is_some() {anyhow::bail!("usage: markdown_html <source.md> <output.html>");}
    export_file(&source_path,&output_path)?;
    println!("Wrote {}",output_path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::export_file;

    #[test]
    fn refuses_to_overwrite_source_through_path_alias() {
        let dir=std::env::temp_dir().join(format!("pureoffice-html-cli-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        let source=dir.join("source.md");
        let alias=dir.join("nested/../source.md");
        let original=b"# keep this source\r\n";
        std::fs::write(&source,original).unwrap();
        assert!(export_file(&source,&alias).is_err());
        assert_eq!(std::fs::read(&source).unwrap(),original);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
