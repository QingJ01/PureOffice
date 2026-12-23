//! 主题 / 配色 / 字体方案: the built-in themes of the 设计 tab and switching a
//! deck's theme. A theme here is a colour scheme (`a:clrScheme`), a font
//! scheme (`a:fontScheme`) and a master background; the theme parts are
//! rewritten and the deck read back, so every scheme colour and theme font
//! (placeholders, shapes, text) follows.

use crate::xml::{esc, parse, start_tag, without_attr};
use crate::{Error, Presentation, Rgb};

/// dk1 lt1 dk2 lt2 accent1–6 hlink folHlink, in `a:clrScheme` order.
pub const SLOTS: [&str; 12] = ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorScheme { pub zh: &'static str, pub en: &'static str, pub colors: [Rgb; 12] }

/// (latin, east Asian) typefaces for headings and body text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontScheme { pub zh: &'static str, pub en: &'static str, pub major: (&'static str, &'static str), pub minor: (&'static str, &'static str) }

/// The master background a theme sets: a scheme colour, maybe tinted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Background { Bg1, Bg2, Tint(&'static str) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme { pub zh: &'static str, pub en: &'static str, pub colors: usize, pub fonts: usize, pub background: Background, pub dark: bool }

pub const COLOR_SCHEMES: [ColorScheme; 8] = [
    ColorScheme { zh: "标准", en: "Standard", colors: [0x000000, 0xFFFFFF, 0x1F2A44, 0xE7E9EE, 0x2B6CD8, 0xE8743B, 0x4CA35A, 0xF2B035, 0x8E5CC5, 0x2CA6A4, 0x1A62C9, 0x7A4FB0] },
    ColorScheme { zh: "海洋", en: "Ocean", colors: [0x0B1F2E, 0xFFFFFF, 0x0B3954, 0xE3F1F6, 0x087E8B, 0x1B98E0, 0x13315C, 0xF4A259, 0x5BC0BE, 0xC9485B, 0x1B6FB8, 0x5C4D9A] },
    ColorScheme { zh: "森林", en: "Forest", colors: [0x1B2A1F, 0xFFFFFF, 0x2D4A35, 0xEEF3E8, 0x3A7D44, 0x9DC08B, 0x6B8F2A, 0xD9A441, 0x8B5E34, 0x4E8C87, 0x2F7A3A, 0x6E5A2E] },
    ColorScheme { zh: "暖阳", en: "Sunset", colors: [0x2B1B17, 0xFFFFFF, 0x5A2A27, 0xFBEEE6, 0xE4572E, 0xF3A712, 0xA8201A, 0xEC9A29, 0x7D4E57, 0x29335C, 0xC0392B, 0x8E44AD] },
    ColorScheme { zh: "石墨", en: "Graphite", colors: [0x1E2126, 0xF5F6F7, 0x2E333A, 0xD9DCE1, 0x4F9DDE, 0x9AA5B1, 0xE0B04F, 0x6CC4A1, 0xE07A5F, 0xB39DDB, 0x7FB8F0, 0xB39DDB] },
    ColorScheme { zh: "紫罗兰", en: "Violet", colors: [0x1F1630, 0xFFFFFF, 0x3D2C5E, 0xF1ECF8, 0x6A4C93, 0xC77DFF, 0x3F88C5, 0xF7B267, 0xE56399, 0x52B788, 0x5E3FB0, 0x9C6ADE] },
    ColorScheme { zh: "中国红", en: "Crimson", colors: [0x231815, 0xFFFFFF, 0x5C1A1B, 0xFAF1E6, 0xC8102E, 0xD4A017, 0x8C1C13, 0x2F4858, 0xBF8B5E, 0x5C946E, 0xB0272E, 0x8A5A2B] },
    ColorScheme { zh: "薄荷", en: "Mint", colors: [0x14302A, 0xFFFFFF, 0x1F4D44, 0xE8F7F2, 0x2BB5A0, 0x7BD389, 0x2D82B7, 0xF2C14E, 0xF78154, 0x5D576B, 0x168F7E, 0x5D576B] },
];

pub const FONT_SCHEMES: [FontScheme; 6] = [
    FontScheme { zh: "等线", en: "DengXian", major: ("等线 Light", "等线 Light"), minor: ("等线", "等线") },
    FontScheme { zh: "微软雅黑", en: "YaHei", major: ("微软雅黑", "微软雅黑"), minor: ("微软雅黑", "微软雅黑") },
    FontScheme { zh: "黑体 / 宋体", en: "Hei / Song", major: ("Arial", "黑体"), minor: ("Times New Roman", "宋体") },
    FontScheme { zh: "楷体 / 仿宋", en: "Kai / FangSong", major: ("Georgia", "楷体"), minor: ("Georgia", "仿宋") },
    FontScheme { zh: "Arial", en: "Arial", major: ("Arial", "微软雅黑"), minor: ("Arial", "微软雅黑") },
    FontScheme { zh: "Georgia", en: "Georgia", major: ("Georgia", "宋体"), minor: ("Helvetica", "宋体") },
];

pub const THEMES: [Theme; 8] = [
    Theme { zh: "默认", en: "Default", colors: 0, fonts: 0, background: Background::Bg1, dark: false },
    Theme { zh: "海洋", en: "Ocean", colors: 1, fonts: 1, background: Background::Bg2, dark: false },
    Theme { zh: "森林", en: "Forest", colors: 2, fonts: 2, background: Background::Bg1, dark: false },
    Theme { zh: "暖阳", en: "Sunset", colors: 3, fonts: 1, background: Background::Tint("accent2"), dark: false },
    Theme { zh: "石墨", en: "Graphite", colors: 4, fonts: 4, background: Background::Bg1, dark: true },
    Theme { zh: "紫罗兰", en: "Violet", colors: 5, fonts: 5, background: Background::Bg2, dark: false },
    Theme { zh: "中国红", en: "Crimson", colors: 6, fonts: 3, background: Background::Bg1, dark: false },
    Theme { zh: "薄荷", en: "Mint", colors: 7, fonts: 0, background: Background::Tint("accent1"), dark: false },
];

impl Background {
    /// The `p:bg` element.
    fn xml(self) -> String {
        let c = match self { Background::Bg1 => r#"<a:schemeClr val="bg1"/>"#.to_string(), Background::Bg2 => r#"<a:schemeClr val="bg2"/>"#.to_string(), Background::Tint(slot) => format!(r#"<a:schemeClr val="{slot}"><a:lumMod val="10000"/><a:lumOff val="90000"/></a:schemeClr>"#) };
        format!("<p:bg><p:bgPr><a:solidFill>{c}</a:solidFill><a:effectLst/></p:bgPr></p:bg>")
    }
}

fn clr_scheme_xml(s: &ColorScheme) -> String {
    let slots: String = SLOTS.iter().zip(s.colors).map(|(n, c)| format!(r#"<a:{n}><a:srgbClr val="{c:06X}"/></a:{n}>"#)).collect();
    format!(r#"<a:clrScheme name="{}">{slots}</a:clrScheme>"#, esc(s.zh))
}

fn font_scheme_xml(f: &FontScheme) -> String {
    let one = |tag: &str, (latin, ea): (&str, &str)| format!(r#"<a:{tag}><a:latin typeface="{}"/><a:ea typeface="{}"/><a:cs typeface=""/></a:{tag}>"#, esc(latin), esc(ea));
    format!(r#"<a:fontScheme name="{}">{}{}</a:fontScheme>"#, esc(f.zh), one("majorFont", f.major), one("minorFont", f.minor))
}

/// Names the theme, however its old name is quoted.
fn name_theme(xml: &mut String, name: &str) -> bool {
    let Some(root) = parse(xml).filter(|r| r.local() == "theme") else { return false };
    let (end, closed) = start_tag(xml, &root);
    let tag = root.span.0..end - 1 - closed as usize;
    let new = format!("{} name=\"{}\"", without_attr(&xml[tag.clone()], "name"), esc(name));
    xml.replace_range(tag, &new);true
}

/// The `a:` prefix, for a theme part written with another one.
fn declare_a(xml: &mut String) {
    let Some(root) = parse(xml).filter(|r| !r.attrs.iter().any(|(k, _)| k == "xmlns:a")) else { return };
    let (end, closed) = start_tag(xml, &root);
    xml.insert_str(end - 1 - closed as usize, r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#);
}

/// Replaces the element at `path` under the root of `xml` with `new`.
fn replace_el(xml: &mut String, path: &[&str], new: &str) -> bool {
    let Some(root) = parse(xml) else { return false };
    let Some(e) = root.path(path) else { return false };
    let span = e.span;xml.replace_range(span.0..span.1, new);true
}

const LIGHT_MAP: &str = r#"bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2""#;
const DARK_MAP: &str = r#"bg1="dk1" tx1="lt1" bg2="dk2" tx2="lt2""#;

impl Presentation {
    /// Every theme part the deck uses: the presentation's and its masters'.
    pub fn theme_parts(&self) -> Vec<String> {
        let mut out: Vec<String> = self.pkg.rels(&self.main).into_iter().filter(|r| r.short_kind() == "theme").map(|r| r.target).collect();
        for m in self.slide_masters() { for r in self.pkg.rels(&m) { if r.short_kind() == "theme" && !out.contains(&r.target) { out.push(r.target); } } }
        out
    }

    pub fn slide_masters(&self) -> Vec<String> { self.pkg.rels(&self.main).into_iter().filter(|r| r.short_kind() == "slideMaster").map(|r| r.target).collect() }

    /// The current colours in [`SLOTS`] order (black for missing ones).
    pub fn color_scheme(&self) -> [Rgb; 12] { SLOTS.map(|n| self.theme.colors.get(n).copied().unwrap_or(0)) }

    /// Whether the masters map the background to the dark colours.
    pub fn dark_theme(&self) -> bool { self.theme.map.get("bg1").is_some_and(|v| v == "dk1") }

    /// Writes the model out and reads it back (scheme colours re-resolved).
    fn reread(&mut self, patch: impl FnOnce(&mut Presentation) -> Result<(), String>) -> Result<(), String> {
        let bytes = self.save()?;
        let mut next = Presentation::open(&bytes).map_err(|e: Error| e.to_string())?;
        patch(&mut next)?;
        let bytes = next.pkg.write_checked().map_err(|e| e.to_string())?;
        *self = Presentation::open(&bytes).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn patch_themes(&mut self, f: &dyn Fn(&mut String) -> bool) -> Result<(), String> {
        let parts = self.theme_parts();
        if parts.is_empty() { return Err("this presentation has no theme part".into()); }
        for part in parts {
            let Some(mut xml) = self.pkg.text(&part) else { continue };
            declare_a(&mut xml);
            if !f(&mut xml) { return Err(format!("cannot update theme part {part}")); }
            self.pkg.put(&part, xml, None);
        }
        Ok(())
    }

    /// 颜色: switches the colour scheme (one call = one undoable change).
    pub fn set_color_scheme(&mut self, s: &ColorScheme) -> Result<(), String> {
        let xml = clr_scheme_xml(s);
        self.reread(|p| p.patch_themes(&|t| replace_el(t, &["themeElements", "clrScheme"], &xml)))
    }

    /// 字体: switches the heading and body fonts.
    pub fn set_font_scheme(&mut self, f: &FontScheme) -> Result<(), String> {
        let xml = font_scheme_xml(f);
        self.reread(|p| p.patch_themes(&|t| replace_el(t, &["themeElements", "fontScheme"], &xml)))
    }

    /// 主题: colours, fonts, master background and light/dark mapping together.
    pub fn apply_theme(&mut self, t: &Theme) -> Result<(), String> {
        let (colors, fonts) = (clr_scheme_xml(&COLOR_SCHEMES[t.colors]), font_scheme_xml(&FONT_SCHEMES[t.fonts]));
        self.reread(|p| {
            p.patch_themes(&|x| {
                name_theme(x, t.zh) && replace_el(x, &["themeElements", "clrScheme"], &colors) && replace_el(x, &["themeElements", "fontScheme"], &fonts)
            })?;
            for m in p.slide_masters() {
                let Some(mut xml) = p.pkg.text(&m) else { continue };
                let Some(root) = parse(&xml) else { continue };
                // The master's background, then its colour map.
                let csld = root.el("cSld").ok_or("slide master without cSld")?;
                match (csld.el("bg"), csld.el("spTree")) {
                    (Some(bg), _) => xml.replace_range(bg.span.0..bg.span.1, &t.background.xml()),
                    (None, Some(tree)) => xml.insert_str(tree.span.0, &t.background.xml()),
                    _ => return Err("slide master without shape tree".into()),
                }
                if let Some(root) = parse(&xml) && let Some(map) = root.el("clrMap") {
                    let mut m2 = map.attrs.iter().filter(|(k, _)| !matches!(k.as_str(), "bg1" | "tx1" | "bg2" | "tx2")).map(|(k, v)| format!(r#" {k}="{}""#, esc(v))).collect::<String>();
                    m2.insert_str(0, &format!(" {}", if t.dark { DARK_MAP } else { LIGHT_MAP }));
                    xml.replace_range(map.span.0..map.span.1, &format!("<p:clrMap{m2}/>"));
                }
                p.pkg.put(&m, xml, None);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, Para, Run, Shape, TextBody};

    fn shape_with_scheme_fill(p: &mut Presentation) {
        // A shape filled with accent1 and text in accent2, as another app writes them.
        let mut s = Shape::new(40, "Accent", "rect", (0, 0, 2_000_000, 1_000_000));s.fill = Some(0x123456);
        s.text = Some(TextBody { scale: 1., paras: vec![Para { def_size: 18., runs: vec![Run { text: "themed".into(), color: Some(0x654321), ..Default::default() }], ..Default::default() }], ..Default::default() });
        p.slides[0].shapes.push(s);p.slides[0].dirty = true;
        let bytes = p.save().unwrap();*p = Presentation::open(&bytes).unwrap();
        let part = p.slides[0].part.clone();
        let xml = p.pkg.text(&part).unwrap().replace(r#"<a:srgbClr val="123456"/>"#, r#"<a:schemeClr val="accent1"/>"#).replace(r#"<a:srgbClr val="654321"/>"#, r#"<a:schemeClr val="accent2"/>"#);
        assert!(xml.contains("accent1") && xml.contains("accent2"));
        p.pkg.put(&part, xml, None);
        *p = Presentation::open(&p.pkg.write()).unwrap();
    }
    fn accent(p: &Presentation) -> &Shape { p.slides[0].shapes.iter().find(|s| s.id == 40).unwrap() }

    #[test]
    fn color_and_font_schemes_round_trip_and_scheme_colours_follow() {
        let mut p = Presentation::new();
        shape_with_scheme_fill(&mut p);
        let first = COLOR_SCHEMES[0].colors;
        p.set_color_scheme(&COLOR_SCHEMES[0]).unwrap();
        assert_eq!(p.color_scheme(), first);
        assert_eq!((accent(&p).fill, accent(&p).text.as_ref().unwrap().paras[0].runs[0].color), (Some(first[4]), Some(first[5])));
        // Edit the text: the run keeps its scheme reference, so the next scheme reaches it.
        let s = p.slides[0].shapes.iter_mut().find(|s| s.id == 40).unwrap();
        s.text.as_mut().unwrap().paras[0].runs[0].text = "themed text".into();s.dirty = true;p.slides[0].dirty = true;
        let ocean = COLOR_SCHEMES[1];
        p.set_color_scheme(&ocean).unwrap();
        assert_eq!(p.color_scheme(), ocean.colors);
        let run = &accent(&p).text.as_ref().unwrap().paras[0].runs[0];
        assert_eq!((accent(&p).fill, run.color, run.text.as_str()), (Some(ocean.colors[4]), Some(ocean.colors[5]), "themed text"));
        let theme_xml = p.pkg.text(&p.theme_parts()[0]).unwrap();
        assert!(theme_xml.contains(r#"<a:clrScheme name="海洋">"#) && theme_xml.contains(r#"<a:accent1><a:srgbClr val="087E8B"/></a:accent1>"#));
        p.set_font_scheme(&FONT_SCHEMES[2]).unwrap();
        assert_eq!((p.theme.major_font.as_str(), p.theme.minor_font.as_str()), ("黑体", "宋体"));
        let title = p.slides[0].shapes.iter().find(|s| s.ph.as_ref().is_some_and(|(t, _)| t == "ctrTitle" || t == "title")).unwrap();
        assert_eq!(title.text.as_ref().unwrap().font.0, "黑体", "titles draw in the heading font");
        assert_eq!(accent(&p).text.as_ref().unwrap().font.0, "宋体");
        // Saved and opened again, still there.
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!((back.color_scheme(), back.theme.minor_font.as_str()), (ocean.colors, "宋体"));
    }

    /// Another program's theme part: single quotes, a declaration, a prefix of its own.
    #[test]
    fn a_theme_goes_over_an_imported_one_however_it_is_written() {
        const NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
        for prefix in ["a:", "", "d:"] {
            let mut p = Presentation::new();
            let part = p.theme_parts()[0].clone();
            let xml = p.pkg.text(&part).unwrap();
            let root = parse(&xml).unwrap();
            let decl = if prefix.is_empty() { "xmlns".to_string() } else { format!("xmlns:{}", prefix.trim_end_matches(':')) };
            let body = xml[start_tag(&xml, &root).0..root.span.1].replace("</a:theme>", "").replace("<a:", &format!("<{prefix}")).replace("</a:", &format!("</{prefix}"));
            p.pkg.put(&part, format!("<?xml version='1.0' encoding='UTF-8'?>\n<!-- <a:theme name=\"no\"> --><{prefix}theme {decl}='{NS}' name = 'Bob&apos;s > \"Imported\"'>{body}</{prefix}theme>"), None);
            let mut p = Presentation::open(&p.pkg.write()).unwrap();
            let t = &THEMES[1];
            p.apply_theme(t).unwrap();
            let back = Presentation::open(&p.save().unwrap()).unwrap();
            let xml = back.pkg.text(&part).unwrap();
            // Well-formed (no attribute twice), named once, every prefix declared.
            let mut r = quick_xml::NsReader::from_str(&xml);
            loop {
                let (ns, ev) = r.read_resolved_event().unwrap();
                match ev {
                    quick_xml::events::Event::Eof => break,
                    quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) => { assert!(!matches!(ns, quick_xml::name::ResolveResult::Unknown(_)), "{xml}"); assert!(e.attributes().all(|a| a.is_ok()), "{xml}"); }
                    _ => {}
                }
            }
            assert_eq!(parse(&xml).unwrap().attr("name"), Some(t.zh), "{xml}");
            assert_eq!((back.color_scheme(), back.theme.minor_font.as_str()), (COLOR_SCHEMES[t.colors].colors, FONT_SCHEMES[t.fonts].minor.1), "{prefix}");
        }
    }

    #[test]
    fn a_dark_theme_maps_text_and_background_to_the_dark_colours() {
        let mut p = Presentation::new();
        let t = THEMES.iter().find(|t| t.dark).unwrap();
        p.apply_theme(t).unwrap();
        let c = COLOR_SCHEMES[t.colors].colors;
        assert!(p.dark_theme());
        assert_eq!(p.background(0), c[0], "bg1 is dk1");
        let title = p.slides[0].shapes.iter().find(|s| s.ph.is_some() && s.kind == Kind::Shape).unwrap();
        assert_eq!(title.text.as_ref().unwrap().color, c[1], "tx1 is lt1");
        // Back to a light theme with a tinted background.
        let light = THEMES.iter().find(|t| matches!(t.background, Background::Tint(_))).unwrap();
        p.apply_theme(light).unwrap();
        assert!(!p.dark_theme());
        let bg = p.background(0);
        assert!(bg != 0xFFFFFF && bg != COLOR_SCHEMES[light.colors].colors[0], "a light tint of the accent: {bg:06X}");
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.background(0), bg);
        assert_eq!(back.color_scheme(), COLOR_SCHEMES[light.colors].colors);
        let theme_xml = back.pkg.text(&back.theme_parts()[0]).unwrap();
        assert!(theme_xml.contains(&format!(r#"name="{}""#, light.zh)));
    }
}
