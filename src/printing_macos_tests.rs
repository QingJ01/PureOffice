use super::pdf_macos;

#[test]
fn pdf_print_operation_uses_a_supported_print_info_copy() {
    let dir=std::env::temp_dir().join(format!("pureoffice-print-test-{}",uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path=dir.join("page.pdf");
    std::fs::write(&path,include_bytes!("../guides/assets/pureoffice-cheatsheet.pdf")).unwrap();
    assert!(unsafe { pdf_macos::print_operation_for_test(&path,"print info regression") });
    let _=std::fs::remove_file(path); let _=std::fs::remove_dir(dir);
}
