//! calamine 读 .xls（与导出实现无关的第三方读者）。
use calamine::{open_workbook_auto, Data, Reader};

fn main() {
    let path = std::env::args().nth(1).expect("xls path");
    let mut wb = open_workbook_auto(&path).expect("open");
    println!("sheets: {:?}", wb.sheet_names());
    for name in wb.sheet_names().to_vec() {
        let range = wb.worksheet_range(&name).expect("range");
        println!("-- {name} rows={} cols={}", range.height(), range.width());
        if let Ok(f) = wb.worksheet_formula(&name) {
            let fs: Vec<String> = f.rows().flat_map(|r| r.iter()).filter(|c| !c.is_empty()).map(|c| c.to_string()).collect();
            println!("  formulas: {fs:?}");
        }
        for (r, row) in range.rows().enumerate().take(10) {
            let vals: Vec<String> = row
                .iter()
                .map(|c: &Data| match c {
                    Data::Empty => "".into(),
                    Data::String(s) => s.clone(),
                    Data::Float(f) => format!("{f}"),
                    Data::Int(i) => format!("{i}"),
                    Data::Bool(b) => format!("{b}"),
                    other => format!("{other:?}"),
                })
                .collect();
            println!("  {r}: {vals:?}");
        }
    }
}
