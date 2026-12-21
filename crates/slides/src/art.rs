//! 艺术字 (text fill, outline, shadow, glow, reflection and `a:prstTxWarp`)
//! and 文字方向 (`a:bodyPr@vert`). The effects are kept per text box: every
//! run is written with them, and they are read from its first run.

use crate::xml::El;
use crate::{Rgb, Theme, hex};

/// 文字方向: `bodyPr@vert`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vert { #[default] Horz, EaVert, Vert, Vert270 }
impl Vert {
    pub fn name(self) -> &'static str { match self { Vert::Horz => "horz", Vert::EaVert => "eaVert", Vert::Vert => "vert", Vert::Vert270 => "vert270" } }
    pub fn of(s: &str) -> Vert { match s { "eaVert" | "mongolianVert" | "wordArtVert" | "wordArtVertRtl" => Vert::EaVert, "vert" => Vert::Vert, "vert270" => Vert::Vert270, _ => Vert::Horz } }
}

/// Run effects of a 艺术字 text box (the fill colour is the runs' own).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextArt {
    /// A top-to-bottom gradient fill instead of the solid colour.
    pub gradient: Option<(Rgb, Rgb)>,
    /// Outline colour and width (pt).
    pub outline: Option<(Rgb, f32)>,
    pub shadow: bool,
    pub glow: Option<Rgb>,
    pub reflection: bool,
}

/// The warps 艺术字 offers (drawn ones; others are kept as read).
pub const WARPS: [(&str, &str, &str); 6] = [("textNoShape", "无转换", "None"), ("textCurveUp", "上弯弧", "Curve up"), ("textCurveDown", "下弯弧", "Curve down"), ("textWave1", "波形", "Wave"), ("textInflate", "膨胀", "Inflate"), ("textDeflate", "收缩", "Deflate")];

/// 艺术字 styles: (中文, English, text colour, effects).
pub fn presets() -> Vec<(&'static str, &'static str, Rgb, TextArt)> {
    vec![
        ("填充：黑色", "Fill: black", 0x262626, TextArt { shadow: true, ..Default::default() }),
        ("填充：蓝色，轮廓", "Fill: blue, outline", 0x4472C4, TextArt { outline: Some((0xFFFFFF, 1.)), shadow: true, ..Default::default() }),
        ("渐变：橙色", "Gradient: orange", 0xED7D31, TextArt { gradient: Some((0xFFC000, 0xED7D31)), ..Default::default() }),
        ("渐变：蓝紫", "Gradient: blue to purple", 0x4472C4, TextArt { gradient: Some((0x5B9BD5, 0x7030A0)), shadow: true, ..Default::default() }),
        ("轮廓：红色", "Outline: red", 0xFFFFFF, TextArt { outline: Some((0xC00000, 1.5)), ..Default::default() }),
        ("发光：金色", "Glow: gold", 0xFFFFFF, TextArt { outline: Some((0xBF9000, 0.75)), glow: Some(0xFFC000), ..Default::default() }),
        ("映像：绿色", "Reflection: green", 0x70AD47, TextArt { reflection: true, ..Default::default() }),
        ("发光映像：蓝色", "Glow and reflection: blue", 0x2F5597, TextArt { glow: Some(0x9DC3E6), reflection: true, ..Default::default() }),
    ]
}

/// The effects of a run's `a:rPr`, if it has any.
pub(crate) fn read(rpr: &El, th: &Theme) -> Option<TextArt> {
    let colour = |e: &El| crate::color(e, th);
    let gradient = rpr.el("gradFill").and_then(|g| { let stops: Vec<Rgb> = g.find("gsLst")?.els("gs").filter_map(colour).collect(); Some((*stops.first()?, *stops.last()?)) });
    let outline = rpr.el("ln").filter(|l| l.el("noFill").is_none()).and_then(|l| Some((crate::fill(l, th)?, l.int("w").map(|w| w as f32 / 12_700.).unwrap_or(0.75))));
    let fx = rpr.el("effectLst");
    let art = TextArt { gradient, outline, shadow: fx.is_some_and(|f| f.el("outerShdw").is_some()), glow: fx.and_then(|f| f.el("glow")).and_then(colour), reflection: fx.is_some_and(|f| f.el("reflection").is_some()) };
    (art != TextArt::default()).then_some(art)
}

/// `a:ln` (goes before the run's fill).
pub(crate) fn ln_xml(a: &TextArt) -> String {
    a.outline.map(|(c, w)| format!(r#"<a:ln w="{}"><a:solidFill><a:srgbClr val="{}"/></a:solidFill></a:ln>"#, (w * 12_700.).round() as i64, hex(c))).unwrap_or_default()
}

/// `a:gradFill` replacing the run's solid fill.
pub(crate) fn fill_xml(a: &TextArt) -> Option<String> {
    a.gradient.map(|(top, bottom)| format!(r#"<a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="{}"/></a:gs><a:gs pos="100000"><a:srgbClr val="{}"/></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/></a:gradFill>"#, hex(top), hex(bottom)))
}

/// `a:effectLst` (after the fill), in schema order: glow, outer shadow, reflection.
pub(crate) fn effects_xml(a: &TextArt) -> String {
    if !a.shadow && a.glow.is_none() && !a.reflection { return String::new(); }
    let glow = a.glow.map(|c| format!(r#"<a:glow rad="101600"><a:srgbClr val="{}"><a:alpha val="60000"/></a:srgbClr></a:glow>"#, hex(c))).unwrap_or_default();
    let shadow = if a.shadow { r#"<a:outerShdw blurRad="38100" dist="38100" dir="2700000" algn="tl" rotWithShape="0"><a:srgbClr val="000000"><a:alpha val="43137"/></a:srgbClr></a:outerShdw>"# } else { "" };
    let reflection = if a.reflection { r#"<a:reflection blurRad="6350" stA="55000" endA="300" endPos="45500" dir="5400000" sy="-100000" algn="bl" rotWithShape="0"/>"# } else { "" };
    format!("<a:effectLst>{glow}{shadow}{reflection}</a:effectLst>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Para, Presentation, Run, Shape, TextBody};

    fn deck(body: TextBody) -> Presentation {
        let mut p = Presentation::new();
        let mut s = Shape::new(9, "WordArt", "rect", (500_000, 500_000, 6_000_000, 1_500_000));s.text = Some(body);
        p.slides[0].shapes = vec![s];p.slides[0].dirty = true;p
    }
    fn body(text: &str) -> TextBody { TextBody { scale: 1., paras: vec![Para { def_size: 18., runs: vec![Run { text: text.into(), size: Some(54.), bold: true, color: Some(0x4472C4), ..Default::default() }], ..Default::default() }], ..Default::default() } }

    #[test]
    fn word_art_effects_and_warps_round_trip() {
        for (_, _, colour, art) in presets() {
            for (warp, ..) in WARPS {
                let mut b = body("艺术字 Art");b.art = Some(art.clone());b.warp = Some(warp.into());b.paras[0].runs[0].color = Some(colour);
                let mut p = deck(b.clone());
                let back = Presentation::open(&p.save().unwrap()).unwrap();
                let t = back.slides[0].shapes[0].text.clone().unwrap();
                assert_eq!((t.art.as_ref(), t.warp.as_deref()), (Some(&art), Some(warp)), "{warp}");
                assert_eq!(t.paras[0].runs[0].color, Some(art.gradient.map_or(colour, |g| g.0)), "a gradient's top is the run colour");
            }
        }
        // The XML is what other editors read: ln before the fill, effects after it, the warp in bodyPr.
        let mut b = body("x");b.art = Some(TextArt { gradient: Some((1, 2)), outline: Some((3, 2.)), shadow: true, glow: Some(4), reflection: true });b.warp = Some("textWave1".into());
        let mut p = deck(b);p.save().unwrap();
        let xml = p.pkg.text(&p.slides[0].part).unwrap();
        let rpr = &xml[xml.find("<a:rPr").unwrap()..xml.find("</a:rPr>").unwrap()];
        let at = |n: &str| rpr.find(n).unwrap_or_else(|| panic!("{n} in {rpr}"));
        assert!(at("<a:ln") < at("<a:gradFill") && at("<a:gradFill") < at("<a:effectLst") && at("<a:glow") < at("<a:outerShdw") && at("<a:outerShdw") < at("<a:reflection"));
        assert!(xml.contains(r#"<a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp>"#));
        assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().any(|i| i.en.contains("WordArt")));
    }

    #[test]
    fn vertical_text_round_trips() {
        for v in [Vert::Horz, Vert::EaVert, Vert::Vert, Vert::Vert270] {
            let mut b = body("竖排");b.vert = v;
            let mut p = deck(b);
            let back = Presentation::open(&p.save().unwrap()).unwrap();
            assert_eq!(back.slides[0].shapes[0].text.as_ref().unwrap().vert, v);
            if v != Vert::Horz { assert!(p.pkg.text(&p.slides[0].part).unwrap().contains(&format!(r#"vert="{}""#, v.name()))); }
        }
        assert_eq!(Vert::of("wordArtVert"), Vert::EaVert);
    }
}
