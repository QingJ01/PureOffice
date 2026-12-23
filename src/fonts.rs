//! The font names the Ribbon offers (the names documents store, as Office
//! and WPS write them) and the family each one renders with here.

use std::collections::HashSet;

/// Names stored in documents, shown as they are.
pub const NAMES: [&str; 12] = ["等线", "宋体", "黑体", "微软雅黑", "楷体", "仿宋", "Calibri", "Arial", "Times New Roman", "Helvetica", "Courier New", "Georgia"];

pub const SIZES: [&str; 16] = ["8", "9", "10", "11", "12", "14", "16", "18", "20", "24", "28", "32", "36", "48", "60", "72"];

/// The installed families, lower-cased. Unset on macOS, which has every face
/// we ask for, and in tests: all of them count as installed then.
static INSTALLED: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();

/// Tell which families are here. Windows Server, and Windows in another
/// language, come without most Chinese faces.
pub fn init(names: Vec<String>) { let _ = INSTALLED.set(names.iter().map(|n| n.to_lowercase()).collect()); }

// Windows lists a face under its Chinese name when it runs in Chinese, else
// under the other. Behind them, the nearest faces of Windows and Linux.
const SONG: &[&str] = &["SimSun", "宋体", "NSimSun", "新宋体", "Noto Serif CJK SC", "Source Han Serif SC", "Microsoft YaHei", "微软雅黑", "Noto Sans CJK SC"];
const HEI: &[&str] = &["SimHei", "黑体", "Microsoft YaHei", "微软雅黑", "Noto Sans CJK SC", "Source Han Sans SC"];
const KAI: &[&str] = &["KaiTi", "楷体", "STKaiti", "华文楷体", "SimSun", "宋体", "Noto Serif CJK SC", "Microsoft YaHei", "微软雅黑", "Noto Sans CJK SC"];
const FANG: &[&str] = &["FangSong", "仿宋", "STFangsong", "华文仿宋", "SimSun", "宋体", "Noto Serif CJK SC", "Microsoft YaHei", "微软雅黑", "Noto Sans CJK SC"];
const YAHEI: &[&str] = &["Microsoft YaHei", "微软雅黑", "Noto Sans CJK SC", "Source Han Sans SC"];
const DENG: &[&str] = &["DengXian", "等线", "Microsoft YaHei", "微软雅黑", "Noto Sans CJK SC", "Source Han Sans SC"];

/// What can draw `name`, best first; None for names we don't know.
fn faces(name: &str, mac: bool) -> Option<&'static [&'static str]> {
    Some(match name {
        "宋体" | "SimSun" | "新宋体" | "NSimSun" => if mac { &["Songti SC"] } else { SONG },
        "黑体" | "SimHei" => if mac { &["Heiti SC"] } else { HEI },
        "楷体" | "KaiTi" | "楷体_GB2312" => if mac { &["Kaiti SC"] } else { KAI },
        "仿宋" | "FangSong" | "仿宋_GB2312" => if mac { &["STFangsong"] } else { FANG },
        "微软雅黑" | "Microsoft YaHei" => if mac { &["PingFang SC"] } else { YAHEI },
        "等线" | "DengXian" => if mac { &["PingFang SC"] } else { DENG },
        "Calibri" | "Aptos" => if mac { &["Helvetica Neue"] } else { &["Calibri", "Carlito", "Segoe UI"] },
        "Arial" => &["Arial", "Liberation Sans"],
        "Times New Roman" => &["Times New Roman", "Liberation Serif"],
        "Helvetica" => if mac { &["Helvetica"] } else { &["Arial", "Liberation Sans"] },
        "Courier New" => &["Courier New", "Liberation Mono"],
        "Georgia" => &["Georgia"],
        _ => return None,
    })
}

fn first(faces: &[&'static str], installed: Option<&HashSet<String>>) -> &'static str {
    let Some(have) = installed else { return faces[0] };
    faces.iter().copied().find(|f| have.contains(&f.to_lowercase())).unwrap_or(crate::theme::UI_FONT)
}

/// The installed family that draws `name`; None for names we don't know
/// (the default UI font is used).
pub fn family(name: &str) -> Option<&'static str> {
    Some(first(faces(name, cfg!(target_os = "macos"))?, INSTALLED.get()))
}

/// The family to ask the system for where a document names `name` itself:
/// that one when it is installed, else the nearest. (Asking for one that
/// isn't logs an error on Windows and draws in Segoe UI.)
pub fn drawn(name: &str) -> &str { stand_in(name, INSTALLED.get()) }

fn stand_in<'a>(name: &'a str, installed: Option<&HashSet<String>>) -> &'a str {
    let Some(have) = installed else { return name };
    if have.contains(&name.to_lowercase()) { return name }
    faces(name, false).map_or(name, |f| first(f, Some(have)))
}

#[cfg(test)]
mod tests {
    use super::{faces, first, stand_in, NAMES};
    use std::collections::HashSet;

    fn have(names: &[&str]) -> HashSet<String> { names.iter().map(|n| n.to_lowercase()).collect() }

    /// Windows Server has 宋体 and 微软雅黑, but not 黑体, 楷体, 仿宋 or 等线.
    #[test]
    fn a_missing_chinese_face_gives_way_to_an_installed_one() {
        let server = have(&["SimSun", "NSimSun", "Microsoft YaHei", "Segoe UI", "Arial", "Times New Roman", "Courier New", "Georgia", "Calibri"]);
        for (name, want) in [("宋体", "SimSun"), ("黑体", "Microsoft YaHei"), ("SimHei", "Microsoft YaHei"), ("楷体", "SimSun"), ("KaiTi", "SimSun"), ("仿宋_GB2312", "SimSun"), ("等线", "Microsoft YaHei"), ("Helvetica", "Arial")] {
            assert_eq!(first(faces(name, false).unwrap(), Some(&server)), want, "{name}");
            assert_eq!(stand_in(name, Some(&server)), want, "{name}");
        }
        for name in NAMES {
            let face = first(faces(name, false).unwrap(), Some(&server));
            assert!(server.contains(&face.to_lowercase()), "{name} asks for {face}");
        }
        // Listed under its Chinese name, and installed: asked for as listed.
        let chinese = have(&["宋体", "黑体", "楷体", "微软雅黑", "Segoe UI"]);
        assert_eq!(first(faces("SimHei", false).unwrap(), Some(&chinese)), "黑体");
        assert_eq!(stand_in("楷体", Some(&chinese)), "楷体");
        // A face we don't know is the system's to find; nothing at all leaves the UI font.
        assert_eq!(stand_in("华文行楷", Some(&chinese)), "华文行楷");
        assert_eq!(first(faces("黑体", false).unwrap(), Some(&have(&["Segoe UI"]))), crate::theme::UI_FONT);
        // Not told what is installed: as named.
        assert_eq!((first(faces("黑体", false).unwrap(), None), stand_in("黑体", None)), ("SimHei", "黑体"));
    }
}
