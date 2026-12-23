use pureoffice_slides::{Kind,Para,Presentation,Run,Shape};

fn shape_mut<'a>(p:&'a mut Presentation,slide:usize,path:&[usize])->Option<&'a mut Shape> {
    let (first,rest)=path.split_first()?;let mut s=p.slides.get_mut(slide)?.shapes.get_mut(*first)?;for i in rest {s=s.children.get_mut(*i)?;}Some(s)
}

pub(super) fn record(before:Presentation,p:&Presentation,undo:&mut Vec<Presentation>,redo:&mut Vec<Presentation>)->bool {
    if super::slides_equal(&before.slides,&p.slides) {return false;}
    undo.push(before);if undo.len()>100 {undo.remove(0);}redo.clear();true
}

pub(super) fn mutate(p:&mut Presentation,undo:&mut Vec<Presentation>,redo:&mut Vec<Presentation>,slide:usize,path:&[usize],f:impl FnOnce(&mut Shape))->bool {
    let before=p.clone();let Some(s)=shape_mut(p,slide,path).filter(|s|s.kind==Kind::Table) else {return false;};f(s);
    if !record(before,p,undo,redo) {return false;}
    if let Some(s)=shape_mut(p,slide,path) {s.dirty=true;}p.slides[slide].dirty=true;true
}

pub(super) fn set_text(s:&mut Shape,row:usize,col:usize,text:&str) {
    let Some((row,col))=s.cell_anchor(row,col) else {return;};
    let Some(cell)=s.table.get_mut(row).and_then(|r|r.get_mut(col)) else {return;};if cell.plain()==text {return;}
    let proto=cell.paras.first().cloned().unwrap_or_default();let run=proto.runs.first().cloned().unwrap_or_default();
    // Emptied, the cell keeps its formatting on an empty run for what is typed next, like a new table's header.
    let run=if text.is_empty() {Run {link:None,field:None,..run}} else {run};let keep=text.is_empty()&&run!=Run {text:run.text.clone(),..Default::default()};
    cell.paras=text.split('\n').map(|line|Para {runs:if line.is_empty()&&!keep {vec![]} else {vec![Run {text:line.into(),..run.clone()}]},..proto.clone()}).collect();
}

pub(super) struct Drag {pub before:Presentation,pub was_dirty:bool,slide:usize,path:Vec<usize>,col:usize,start_x:f32,scale:f32,widths:Vec<i64>}
impl Drag {
    pub fn new(p:&Presentation,was_dirty:bool,slide:usize,path:Vec<usize>,col:usize,start_x:f32,scale:f32)->Option<Self> {
        if !start_x.is_finite()||!scale.is_finite()||scale<=0. {return None;}
        let mut before=p.clone();let s=shape_mut(&mut before,slide,&path)?;if s.kind!=Kind::Table {return None;}let widths=s.table_widths();if col+1>=widths.len() {return None;}
        Some(Self {before,was_dirty,slide,path,col,start_x,scale,widths})
    }
    pub fn update(&self,p:&mut Presentation,x:f32)->bool {
        if !x.is_finite() {return false;}let Some(s)=shape_mut(p,self.slide,&self.path) else {return false;};let mut widths=self.widths.clone();let total=widths[self.col]+widths[self.col+1];if total<2 {return false;}
        let min=(12700*8).min(total/2);let width=(widths[self.col]+((x-self.start_x)/self.scale).round() as i64).clamp(min,total-min);widths[self.col]=width;widths[self.col+1]=total-width;
        if s.table_widths()==widths {return false;}s.table_cols=widths;s.dirty=true;true
    }
    pub fn finish(self,p:&mut Presentation,dirty:&mut bool,undo:&mut Vec<Presentation>,redo:&mut Vec<Presentation>)->bool {
        if shape_mut(p,self.slide,&self.path).is_some_and(|s|s.table_widths()==self.widths) {*p=self.before;*dirty=self.was_dirty;return false;}
        if !record(self.before,p,undo,redo) {*dirty=self.was_dirty;return false;}
        *dirty=true;p.slides[self.slide].dirty=true;true
    }
    pub fn cancel(self,p:&mut Presentation,dirty:&mut bool) {*p=self.before;*dirty=self.was_dirty;}
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_slides::TextBody;

    #[test]
    fn merged_mutations_are_one_step_with_recovery_undo_redo_and_drag_cancel() {
        let mut p=deck();p.slides[0].dirty=true;let mut undo=vec![];let mut redo=vec![];let mut stages=vec![p.clone()];
        for action in 0..7 {assert!(mutate(&mut p,&mut undo,&mut redo,0,&[0],|s| {match action {0=>{s.table_merge([0,0,1,1]);},1=>set_text(s,1,1,"MERGED"),2=>{s.set_cell_fill(1,1,Some(0x145AB4));},3=>{s.table_axis(true,true,1);},4=>{s.table_axis(true,false,1);},5=>{s.table_axis(false,true,1);},_=>{s.table_axis(false,false,1);}}}));stages.push(p.clone());assert_eq!(undo.len(),action+1);}
        let mut dirty=true;let drag=Drag::new(&p,dirty,0,vec![0],0,0.,0.0001).unwrap();assert!(drag.update(&mut p,20.));assert!(drag.finish(&mut p,&mut dirty,&mut undo,&mut redo));stages.push(p.clone());assert!(mutate(&mut p,&mut undo,&mut redo,0,&[0],|s|{s.table_unmerge([1,1,1,1]);}));stages.push(p.clone());
        for state in &stages {let mut saved=state.clone();let reopened=Presentation::open(&saved.save().unwrap()).unwrap();let a=&state.slides[0].shapes[0];let b=&reopened.slides[0].shapes[0];assert_eq!(a.table_spans(),b.table_spans(),"{:?} {:?}",b.kind,b.table_cells);assert_eq!(a.table_widths(),b.table_widths());assert_eq!(a.table.iter().flatten().map(TextBody::plain).collect::<Vec<_>>(),b.table.iter().flatten().map(TextBody::plain).collect::<Vec<_>>());}
        for expected in stages[..stages.len()-1].iter().rev() {let previous=undo.pop().unwrap();redo.push(std::mem::replace(&mut p,previous));same(&p,expected);}assert!(undo.is_empty());for expected in stages.iter().skip(1) {let next=redo.pop().unwrap();undo.push(std::mem::replace(&mut p,next));same(&p,expected);}assert!(redo.is_empty());let n=undo.len();let before=p.clone();let drag=Drag::new(&p,dirty,0,vec![0],0,0.,0.0001).unwrap();drag.update(&mut p,10.);drag.cancel(&mut p,&mut dirty);same(&p,&before);assert_eq!(undo.len(),n);assert!(!mutate(&mut p,&mut undo,&mut redo,0,&[0],|s|{s.table_unmerge([0,0,0,0]);}));assert_eq!(undo.len(),n);
    }

    /// Typing in one cell, then going straight to another by mouse: the text stays in the first.
    #[gpui::test]
    fn clicking_another_cell_stores_the_one_being_edited(cx:&mut gpui::TestAppContext) {
        use crate::slides::SlidesView;use gpui::{Modifiers,MouseButton,MouseDownEvent,MouseUpEvent,VisualTestContext,point,px,size};
        cx.update(crate::input::bind_keys);
        let mut p=deck();p.slides[0].shapes[0].set_frame((0,0,9000000,3600000));
        let (view,cx)=cx.add_window_view(|w,cx|SlidesView::build(p,None,"Cells".into(),w,cx));
        cx.simulate_resize(size(px(1400.),px(900.)));
        fn draw(cx:&mut VisualTestContext) {cx.run_until_parked();cx.update(|w,app|w.draw(app).clear());}
        let press=|cx:&mut VisualTestContext,row:usize,col:usize,times:usize| {
            draw(cx);
            let at=view.read_with(cx,|v,_|{let o=v.ext.canvas_origin.get();point(o.x+px((col as f32+0.5)*3000000.*v.scale),o.y+px((row as f32+0.5)*1200000.*v.scale))});
            for click_count in 1..=times {
                cx.simulate_event(MouseDownEvent {position:at,modifiers:Modifiers::none(),button:MouseButton::Left,click_count,first_mouse:false});
                cx.simulate_event(MouseUpEvent {position:at,modifiers:Modifiers::none(),button:MouseButton::Left,click_count});
            }
            draw(cx);
        };
        let cells=|cx:&mut VisualTestContext|view.read_with(cx,|v,_|v.pres.slides[0].shapes[0].table.iter().map(|r|r.iter().map(TextBody::plain).collect::<Vec<_>>().join(",")).collect::<Vec<_>>());
        press(cx,0,0,2);cx.simulate_input("first");
        press(cx,1,1,2);assert_eq!(cells(cx),["first,,",",,",",,"]);
        // A click inside the cell being edited places its caret; it is still being edited.
        cx.simulate_input("second");press(cx,1,1,1);view.read_with(cx,|v,_|assert_eq!((v.editing,v.edit_cell),(true,Some((0,1,1)))));
        press(cx,2,2,1);assert_eq!(cells(cx),["first,,",",second,",",,"]);
        view.read_with(cx,|v,_|assert_eq!((v.editing,v.tcell,v.undo.len()),(false,(2,2),2)));
        view.update(cx,|v,cx|v.undo(cx));assert_eq!(cells(cx),["first,,",",,",",,"]);
    }

    fn deck()->Presentation {let mut p=Presentation::new();let mut s=Shape::new(1,"Table","rect",(0,0,9144000,5486400));s.kind=Kind::Table;s.table=vec![vec![TextBody {scale:1.,..Default::default()};3];3];p.slides[0].shapes=vec![s];p}
    fn same(p:&Presentation,q:&Presentation) {assert!(crate::slides::slides_equal(&p.slides,&q.slides));}

    /// A header cell emptied and typed into again, here or after a save.
    #[test]
    fn an_emptied_cell_keeps_its_formatting() {
        let mut p=Presentation::new();p.slides[0].shapes=vec![Shape::new_table(1,(0,0,9144000,5486400),2,2,0x2B6CD8)];p.slides[0].dirty=true;
        let look=|p:&Presentation,r:usize|p.slides[0].shapes[0].table[r][0].paras[0].runs.iter().map(|r|(r.text.clone(),r.bold,r.color)).collect::<Vec<_>>();
        for reopen in [false,true] {
            for r in 0..2 {set_text(&mut p.slides[0].shapes[0],r,0,"Name");set_text(&mut p.slides[0].shapes[0],r,0,"");}
            assert_eq!((look(&p,0),look(&p,1)),(vec![(String::new(),true,Some(0xFFFFFF))],vec![]));
            p.slides[0].shapes[0].dirty=true;p.slides[0].dirty=true;if reopen {p=Presentation::open(&p.save().unwrap()).unwrap();}
            set_text(&mut p.slides[0].shapes[0],0,0,"Total");assert_eq!(look(&p,0),[("Total".into(),true,Some(0xFFFFFF))]);
        }
    }

    #[test]
    fn table_mutation_sequence_has_one_to_one_undo_redo() {
        let mut p=deck();let mut undo=vec![];let mut redo=vec![];let mut states=vec![p.clone()];
        for step in 0..6 {assert!(mutate(&mut p,&mut undo,&mut redo,0,&[0],|s|match step {0=>set_text(s,0,0,"Edited"),1=>{s.set_cell_fill(0,0,Some(0x145AB4));},2=>{s.table_axis(true,true,1);},3=>{s.table_axis(true,false,1);},4=>{s.table_axis(false,true,1);},_=>{s.table_axis(false,false,1);}}));states.push(p.clone());assert_eq!(undo.len(),step+1);assert!(redo.is_empty());}
        let mut dirty=true;let drag=Drag::new(&p,dirty,0,vec![0],0,100.,0.0001).unwrap();for x in [105.,110.,125.,140.] {assert!(drag.update(&mut p,x));assert_eq!(undo.len(),6);}assert_eq!(undo.last().unwrap().slides[0].shapes[0].table[0].len(),4);assert!(drag.finish(&mut p,&mut dirty,&mut undo,&mut redo));states.push(p.clone());assert_eq!(undo.len(),7);
        for i in (0..7).rev() {let prev=undo.pop().unwrap();redo.push(std::mem::replace(&mut p,prev));same(&p,&states[i]);assert_eq!(undo.len(),i);assert_eq!(redo.len(),7-i);if i==6 {assert_eq!(p.slides[0].shapes[0].table[0].len(),3);assert_eq!(p.slides[0].shapes[0].table_cols,states[6].slides[0].shapes[0].table_cols);}
            if i==5 {assert_eq!(p.slides[0].shapes[0].table[0].len(),4);}}
        for (i,state) in states.iter().enumerate().skip(1) {let next=redo.pop().unwrap();undo.push(std::mem::replace(&mut p,next));same(&p,state);assert_eq!(undo.len(),i);assert_eq!(redo.len(),7-i);}
        assert!(!mutate(&mut p,&mut undo,&mut redo,0,&[0],|s|set_text(s,0,0,"Edited")));assert_eq!(undo.len(),7);
    }

    #[test]
    fn table_drag_cancel_click_and_return_to_origin_preserve_history_and_dirty() {
        for was_dirty in [false,true] {for movement in [0,1,2] {let mut p=deck();let original=p.clone();let mut dirty=was_dirty;let mut undo=vec![];let mut redo=vec![deck()];let drag=Drag::new(&p,dirty,0,vec![0],0,100.,0.0001).unwrap();if movement!=0 {assert!(drag.update(&mut p,140.));assert_eq!(dirty,was_dirty);same(&drag.before,&original);}
            if movement==1 {drag.cancel(&mut p,&mut dirty);}else {if movement==2 {assert!(drag.update(&mut p,100.));}assert!(!drag.finish(&mut p,&mut dirty,&mut undo,&mut redo));}same(&p,&original);assert_eq!(p.slides[0].shapes[0].dirty,original.slides[0].shapes[0].dirty);assert_eq!(dirty,was_dirty);assert!(undo.is_empty());assert_eq!(redo.len(),1);}}
    }

    #[test]
    fn table_drag_nested_target_limits_and_invalid_mutations() {
        let mut p=deck();let child=p.slides[0].shapes.remove(0);let mut group=Shape::new(2,"Group","rect",(0,0,9144000,5486400));group.kind=Kind::Group;group.children=vec![child];p.slides[0].shapes=vec![group];let mut undo=vec![];let mut redo=vec![deck()];let mut dirty=false;
        assert!(Drag::new(&p,false,0,vec![0,0],2,0.,1.).is_none());assert!(Drag::new(&p,false,0,vec![5],0,0.,1.).is_none());assert!(Drag::new(&p,false,0,vec![0,0],0,0.,0.).is_none());assert!(!mutate(&mut p,&mut undo,&mut redo,0,&[0,0],|s|{s.table_axis(false,false,99);}));assert!(undo.is_empty());assert_eq!(redo.len(),1);
        let mut empty=deck();empty.slides[0].shapes[0].table.clear();assert!(Drag::new(&empty,false,0,vec![0],0,0.,1.).is_none());let before=p.clone();let drag=Drag::new(&p,false,0,vec![0,0],0,0.,1.).unwrap();assert!(!drag.update(&mut p,f32::NAN));assert!(drag.update(&mut p,-10000000.));assert!(drag.finish(&mut p,&mut dirty,&mut undo,&mut redo));assert!(dirty);assert_eq!(undo.len(),1);assert!(redo.is_empty());let widths=p.slides[0].shapes[0].children[0].table_widths();assert_eq!(widths[0],12700*8);assert_eq!(widths.iter().sum::<i64>(),9144000);same(&undo[0],&before);
    }
}
