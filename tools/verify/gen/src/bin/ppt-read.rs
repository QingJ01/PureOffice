//! 读回 .ppt（self round-trip：同一 crate 的读入器），检查写出的结构能被自己读回。
use pureoffice_slides::*;

fn main() {
    let path = std::env::args().nth(1).expect("ppt path");
    let bytes = std::fs::read(&path).expect("read");
    match ppt::import(&bytes) {
        Ok(p) => {
            println!("slides={} size={:?}", p.slides.len(), p.size);
            for (i, s) in p.slides.iter().enumerate() {
                let tables = s.shapes.iter().filter(|x| x.kind == Kind::Table).count();
                let groups = s.shapes.iter().filter(|x| x.kind == Kind::Group).count();
                let txt: Vec<String> = s.shapes.iter().filter_map(|x| x.text.as_ref().map(|t| t.plain())).collect();
                println!(" slide{i}: shapes={} tables={} groups={} transition={:?} text={:?}", s.shapes.len(), tables, groups, s.transition.kind, txt);
            }
        }
        Err(e) => println!("import error: {e:?}"),
    }
}
