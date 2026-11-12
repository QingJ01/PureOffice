//! Measured cell text layout shared by the grid and PDF export; no GPUI types.

use pureoffice_sheet::calc::types::{Alignment,CellType,HorizontalAlignment as H,VerticalAlignment as V};
use unicode_segmentation::UnicodeSegmentation;

pub fn font_px(size:i32)->f32 {(if size>0 {size} else {11}) as f32*13./11.}
pub fn font_family(name:&str)->&'static str {crate::fonts::family(name).unwrap_or(crate::theme::UI_FONT)}

#[derive(Clone,Copy,Debug,PartialEq)]
pub enum Horizontal {Left,Center,Right}

pub fn horizontal(alignment:Option<&Alignment>,kind:Option<CellType>) -> Horizontal {
    match alignment.map(|a|&a.horizontal) {
        Some(H::Center|H::CenterContinuous)=>Horizontal::Center,
        Some(H::Right)=>Horizontal::Right,
        None|Some(H::General)=>match kind {Some(CellType::Number)=>Horizontal::Right,Some(CellType::LogicalValue|CellType::ErrorValue)=>Horizontal::Center,_=>Horizontal::Left},
        _=>Horizontal::Left,
    }
}

pub fn block_top(alignment:Option<&Alignment>,height:f32,block_height:f32,unit:f32) -> f32 {
    let pad=3.*unit;
    match alignment.map(|a|&a.vertical) {
        Some(V::Top|V::Justify)=>2.*unit,
        Some(V::Center|V::Distributed)=>pad+(height-2.*pad-block_height).max(0.)/2.,
        _=>(height-pad-block_height).max(0.),
    }
}

pub fn lines(text:&str,width:f32,wrap:bool,mut measure:impl FnMut(&str)->f32) -> Vec<String> {
    let mut out=vec![];
    for paragraph in text.replace("\r\n","\n").replace('\r',"\n").split('\n') {
        if !wrap {out.push(paragraph.into());continue;}
        let mut line=String::new();
        for word in paragraph.split_word_bounds() {
            if word.chars().all(char::is_whitespace) {if !line.is_empty() {line.push_str(word);}continue;}
            if !line.is_empty()&&measure(&format!("{line}{word}"))>width {out.push(line.trim_end().into());line.clear();}
            if measure(word)<=width {line.push_str(word);} else {
                for grapheme in word.graphemes(true) {
                    if !line.is_empty()&&measure(&format!("{line}{grapheme}"))>width {out.push(std::mem::take(&mut line));}
                    line.push_str(grapheme);
                }
            }
        }
        out.push(line.trim_end().into());
    }
    out
}

pub fn single_line(text:String) -> String {
    if text.contains(['\r','\n']) {text.replace("\r\n"," ").replace(['\r','\n']," ")} else {text}
}

pub struct WrappedLayout {
    pub lines:Vec<String>,
    pub width:f32,
    pub line_height:f32,
    pub top:f32,
}

impl WrappedLayout {
    pub fn visible_lines(&self,height:f32) -> impl Iterator<Item=(f32,&str)> {
        self.lines.iter().enumerate().map(|(i,s)|(self.top+i as f32*self.line_height,s.as_str()))
            .take_while(move |(y,_)|*y<height).filter(move |(y,_)|*y+self.line_height>0.)
    }
}

pub fn wrapped_layout(text:&str,width:f32,height:f32,line_height:f32,unit:f32,alignment:Option<&Alignment>,measure:impl FnMut(&str)->f32) -> WrappedLayout {
    let width=width.max(0.);let line_height=line_height.max(1.);
    let lines=lines(text,width,true,measure);
    let block_height=lines.len() as f32*line_height;
    let top=match alignment.map(|a|&a.vertical) {
        Some(V::Top|V::Justify)=>2.*unit,
        Some(V::Center|V::Distributed)=>(height-block_height)/2.,
        _=>height-3.*unit-block_height,
    };
    WrappedLayout {lines,width,line_height,top}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(s:&str) -> f32 {s.graphemes(true).count() as f32}

    #[test]
    fn word_cjk_grapheme_long_word_and_hard_breaks() {
        assert_eq!(lines("alpha beta gamma",10.,true,measure),["alpha beta","gamma"]);
        assert_eq!(lines("甲乙丙丁",2.,true,measure),["甲乙","丙丁"]);
        assert_eq!(lines("a\u{301}a\u{301}",1.,true,measure),["a\u{301}","a\u{301}"]);
        assert_eq!(lines("abcdefgh",3.,true,measure),["abc","def","gh"]);
        assert_eq!(lines("one\r\n\r\ntwo\rthree",20.,true,measure),["one","","two","three"]);
        assert_eq!(lines("alpha beta",1.,false,|_|panic!("unwrapped text must not be measured")),["alpha beta"]);
        assert_eq!(single_line("one\r\ntwo\rthree\nfour".into()),"one two three four");
        assert_eq!(single_line("unwrapped 中文".into()),"unwrapped 中文");
        assert_eq!(lines("",0.,true,measure),[""]);
        assert_eq!(lines("abc",0.,true,measure),["a","b","c"]);
        assert_eq!(lines("👩‍👩‍👧‍👦X",0.,true,measure),["👩‍👩‍👧‍👦","X"]);
        assert_eq!(lines("  alpha  beta  ",12.,true,measure),["alpha  beta"]);
    }

    #[test]
    fn wrapped_cell_block_positions_zoom_merge_width_and_clipping() {
        for zoom in [0.5,1.,1.5,2.] {
            for (vertical,y) in [(V::Top,2.),(V::Justify,2.),(V::Center,10.),(V::Distributed,10.),(V::Bottom,17.)] {
                let alignment=Alignment {vertical,wrap_text:true,..Default::default()};
                let layout=wrapped_layout("alpha beta gamma delta",10.*zoom,80.*zoom,20.*zoom,zoom,Some(&alignment),|s|measure(s)*zoom);
                assert_eq!(layout.lines,["alpha beta","gamma","delta"]);
                assert!((layout.top-y*zoom).abs()<0.01);
                assert_eq!(layout.visible_lines(80.*zoom).count(),3);
            }
        }
        let narrow=wrapped_layout("alpha beta gamma",6.,100.,10.,1.,None,measure);
        let merged=wrapped_layout("alpha beta gamma",18.,100.,10.,1.,None,measure);
        assert_eq!(narrow.lines.len(),3);assert_eq!(merged.lines.len(),1);assert_eq!(merged.width,18.);
        let clipped=wrapped_layout("a b c d e f",1.,12.,10.,1.,None,measure);
        assert_eq!(clipped.visible_lines(12.).collect::<Vec<_>>(),[(-1.,"f")]);
        let centered=wrapped_layout("a b c d e f",1.,12.,10.,1.,Some(&Alignment {vertical:V::Center,..Default::default()}),measure);
        assert_eq!(centered.visible_lines(12.).collect::<Vec<_>>(),[(-4.,"c"),(6.,"d")]);
        let empty=wrapped_layout("",-1.,0.,0.,1.,None,measure);assert_eq!(empty.width,0.);assert_eq!(empty.visible_lines(0.).count(),0);
    }

    #[test]
    fn horizontal_alignment_and_default_bottom() {
        assert_eq!(block_top(None,80.,20.,1.),57.);
        for (horizontal_alignment,kind,expected) in [(H::Left,CellType::Number,Horizontal::Left),(H::Right,CellType::Text,Horizontal::Right),(H::Center,CellType::Text,Horizontal::Center),(H::CenterContinuous,CellType::Text,Horizontal::Center),(H::General,CellType::Number,Horizontal::Right),(H::General,CellType::Text,Horizontal::Left),(H::General,CellType::LogicalValue,Horizontal::Center),(H::General,CellType::ErrorValue,Horizontal::Center)] {
            let a=Alignment {horizontal:horizontal_alignment,..Default::default()};assert_eq!(horizontal(Some(&a),Some(kind)),expected);
        }
    }
}
