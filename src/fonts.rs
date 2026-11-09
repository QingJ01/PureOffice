//! The font names the Ribbon offers (the names documents store, as Office
//! and WPS write them) and the family each one renders with here.

/// Names stored in documents, shown as they are.
pub const NAMES: [&str; 12] = ["等线", "宋体", "黑体", "微软雅黑", "楷体", "仿宋", "Calibri", "Arial", "Times New Roman", "Helvetica", "Courier New", "Georgia"];

pub const SIZES: [&str; 16] = ["8", "9", "10", "11", "12", "14", "16", "18", "20", "24", "28", "32", "36", "48", "60", "72"];

/// The installed family that draws `name`; None for names we don't know
/// (the default UI font is used).
pub fn family(name: &str) -> Option<&'static str> {
    let mac = cfg!(target_os = "macos");
    Some(match name {
        "宋体" | "SimSun" | "新宋体" | "NSimSun" => if mac { "Songti SC" } else { "SimSun" },
        "黑体" | "SimHei" => if mac { "Heiti SC" } else { "SimHei" },
        "楷体" | "KaiTi" | "楷体_GB2312" => if mac { "Kaiti SC" } else { "KaiTi" },
        "仿宋" | "FangSong" | "仿宋_GB2312" => if mac { "STFangsong" } else { "FangSong" },
        "微软雅黑" | "Microsoft YaHei" => if mac { "PingFang SC" } else { "Microsoft YaHei" },
        "等线" | "DengXian" => if mac { "PingFang SC" } else { "DengXian" },
        "Calibri" | "Aptos" => if mac { "Helvetica Neue" } else { "Calibri" },
        "Arial" => "Arial",
        "Times New Roman" => "Times New Roman",
        "Helvetica" => if mac { "Helvetica" } else { "Arial" },
        "Courier New" => "Courier New",
        "Georgia" => "Georgia",
        _ => return None,
    })
}
