use super::*;

pub(super) const PANEL_W:f32=240.;

#[derive(Clone,Copy,Default,PartialEq,Eq)]
pub(super) enum Tool { #[default] Select, Note, Ink }

#[derive(Clone)]
pub(super) struct EditState {
    pdf:Option<Pdf>,
    annots:HashMap<usize,Vec<Anno>>,
    new_annots:HashMap<usize,Vec<Anno>>,
    removed_annots:HashMap<usize,Vec<usize>>,
    forms:HashMap<usize,Vec<FormField>>,
    form_edits:HashMap<FormId,FormEdit>,
    rot:HashMap<usize,i32>,
    gone:HashSet<usize>,
    pub(super) order:Vec<usize>,
}

impl EditState {
    pub(super) fn capture(v:&PdfView)->Self {
        Self {pdf:v.pdf.clone(),annots:v.annots.clone(),new_annots:v.new_annots.clone(),removed_annots:v.removed_annots.clone(),forms:v.forms.clone(),form_edits:v.form_edits.clone(),rot:v.rot.clone(),gone:v.gone.clone(),order:v.order.clone()}
    }
}

pub(super) fn ink(name:&str)->[f32;3] {
    let c=pureoffice_core::wordart::ink(name);
    [c.r as f32/255.,c.g as f32/255.,c.b as f32/255.]
}

pub(super) fn rotate(a:&mut Anno,deg:i32,w:f32,h:f32) {
    if a.quads.is_empty() && matches!(a.kind,AnnoKind::Highlight|AnnoKind::Underline) {
        a.quads=a.rects.iter().map(|&(x,y,w,h)|[(x,y),(x+w,y),(x,y+h),(x+w,y+h)]).collect();
    }
    let at=|(x,y):(f32,f32)| {let (x,y,_,_)=PdfView::rot_rect((x,y,0.,0.),deg,w,h);(x,y)};
    for r in &mut a.rects {*r=PdfView::rot_rect(*r,deg,w,h);}
    for q in &mut a.quads {for p in q {*p=at(*p);}}
    if let AnnoKind::Ink(strokes)=&mut a.kind {for s in strokes {for p in s {*p=at(*p);}}}
}

fn stroke_annotation(points:Vec<(f32,f32)>)->Option<Anno> {
    if points.len()<2 {return None;}
    let (mut x,mut y,mut r,mut b)=(f32::INFINITY,f32::INFINITY,f32::NEG_INFINITY,f32::NEG_INFINITY);
    for &(px,py) in &points {x=x.min(px);y=y.min(py);r=r.max(px);b=b.max(py);}
    Some(Anno {rects:vec![(x-2.,y-2.,r-x+4.,b-y+4.)],kind:AnnoKind::Ink(vec![points]),color:ink("blue"),..Default::default()})
}

impl PdfView {
    pub(super) fn push_history(&mut self,s:EditState) {
        if self.undo.len()>=50 {self.undo.remove(0);}
        self.undo.push(s); self.redo.clear();
    }
    pub(super) fn checkpoint(&mut self) {self.push_history(EditState::capture(self));}
    pub(super) fn history(&mut self,redo:bool,cx:&mut Context<Self>) {
        self.stroke=None;
        let state=if redo {self.redo.pop()} else {self.undo.pop()};
        let Some(s)=state else {return};
        let current=EditState::capture(self);
        if redo {self.undo.push(current);} else {self.redo.push(current);}
        let same_pdf=match (&self.pdf,&s.pdf) {
            (Some(a),Some(b))=>std::ptr::eq(a.bytes(),b.bytes()),
            (None,None)=>true,
            _=>false,
        };
        let structural=!same_pdf||self.annots!=s.annots||self.new_annots!=s.new_annots||self.removed_annots!=s.removed_annots||self.rot!=s.rot||self.gone!=s.gone||self.order!=s.order;
        self.pdf=s.pdf;self.annots=s.annots;self.new_annots=s.new_annots;self.removed_annots=s.removed_annots;self.forms=s.forms;self.form_edits=s.form_edits;self.rot=s.rot;self.gone=s.gone;self.order=s.order;
        self.bookmarks=self.pdf.as_ref().map(Pdf::bookmarks).unwrap_or_default();
        if structural {
            self.generation=self.generation.wrapping_add(1);self.pending.clear();self.cache.clear();self.chars.clear();self.forget_text();
        }
        self.sel=None;self.menu=None;self.active_form=None;self.form_menu=None;self.dragging=false;self.drag_at=None;self.thumb_drag=None;self.thumb_target=None;
        // A save being written may hold what this takes back.
        self.changed=self.saver.running()||self.snapshot().as_deref()!=self.saved_pdf.as_ref().map(Pdf::bytes);
        if !self.changed {self.saver.unchanged();}
        self.note=None;
        cx.emit(DocViewEvent::Changed);cx.notify();
    }
    pub(super) fn annotation_changed(&mut self,cx:&mut Context<Self>) {
        self.changed=true;self.note=None;
        cx.emit(DocViewEvent::Changed);cx.notify();
    }
    pub(super) fn push_annotation(&mut self,page:usize,mut a:Anno) {
        a.source=None;
        self.new_annots.entry(page).or_default().push(a.clone());self.annots.entry(page).or_default().push(a);
    }
    fn remove_annotation_inner(&mut self,page:usize,index:usize)->bool {
        let Some(annots)=self.annots.get_mut(&page) else {return false};
        if index>=annots.len() {return false;}
        let a=annots.remove(index);
        if let Some(id)=a.source {self.removed_annots.entry(page).or_default().push(id);}
        else if let Some(pending)=self.new_annots.get_mut(&page) && let Some(i)=pending.iter().position(|v|*v==a) {pending.remove(i);}
        true
    }
    pub(super) fn delete_annotation(&mut self,page:usize,index:usize,cx:&mut Context<Self>) {
        if self.annots.get(&page).is_none_or(|v|index>=v.len()) {return;}
        self.checkpoint();self.remove_annotation_inner(page,index);self.annotation_changed(cx);
    }
    pub(super) fn set_tool(&mut self,tool:Tool,cx:&mut Context<Self>) {
        self.finish_stroke(cx);self.tool=if self.tool==tool {Tool::Select} else {tool};
        self.sel=None;self.dragging=false;
        self.note=match self.tool {
            Tool::Note=>Some(crate::settings::tr("点击页面放置便签；Esc 取消","Click a page to place a note; Esc cancels").into()),
            Tool::Ink=>Some(crate::settings::tr("在页面拖动绘制；Esc 取消当前笔画并退出","Drag on a page to draw; Esc cancels the current stroke and exits").into()),
            Tool::Select=>None,
        };cx.notify();
    }
    pub(super) fn annotation_down(&mut self,pos:Point<Pixels>,window:&mut Window,cx:&mut Context<Self>)->bool {
        if self.tool==Tool::Select {return false;}
        let Some((p,x,y))=self.locate(pos) else {return true};
        let Some((_,w,h))=self.vis().into_iter().find(|v|v.0==p) else {return true};
        if x<0. || y<0. || x>w || y>h {return true;}
        match self.tool {
            Tool::Note=>{self.tool=Tool::Select;self.open_note(p,None,(x.min((w-18.).max(0.)),y.min((h-18.).max(0.))),window,cx);}
            Tool::Ink=>{self.stroke=Some((p,vec![(x,y)]));cx.notify();}
            Tool::Select=>{}
        }true
    }
    pub(super) fn annotation_move(&mut self,pos:Point<Pixels>,pressed:bool,cx:&mut Context<Self>)->bool {
        if self.stroke.is_none() {return false;}
        if !pressed {self.finish_stroke(cx);return true;}
        let at=self.locate(pos);
        if let Some((p,x,y))=at && let Some((_,w,h))=self.vis().into_iter().find(|v|v.0==p) && x>=0. && y>=0. && x<=w && y<=h
            && let Some((page,pts))=&mut self.stroke && *page==p && pts.len()<4096
            && pts.last().is_none_or(|&(a,b)|(x-a).hypot(y-b)>=0.5) {pts.push((x,y));cx.notify();}
        true
    }
    pub(super) fn finish_stroke(&mut self,cx:&mut Context<Self>) {
        if let Some((p,points))=self.stroke.take() && let Some(a)=stroke_annotation(points) {
            self.checkpoint();self.push_annotation(p,a);self.annotation_changed(cx);
        }
    }
    pub(super) fn open_note(&mut self,page:usize,index:Option<usize>,at:(f32,f32),window:&mut Window,cx:&mut Context<Self>) {
        let text=index.and_then(|i|self.annots.get(&page)?.get(i)).and_then(|a|match &a.kind {AnnoKind::Text(t)=>Some(t.clone()),_=>None});
        if index.is_some() && text.is_none() {return;}
        self.note_target=Some((page,index,at));
        self.dialogs.update(cx,|d,cx|d.open_comment_edit("pdf-note",&text.unwrap_or_default(),window,cx));
    }
    pub(super) fn apply_note(&mut self,text:&str,cx:&mut Context<Self>) {
        let Some((page,index,(x,y)))=self.note_target.take() else {return};
        if text.trim().is_empty() || text.len()>32768 {self.note=Some(crate::settings::tr("便签不能为空或超过 32768 字节","Note must contain 1–32768 bytes").into());cx.notify();return;}
        let mut a=if let Some(i)=index {
            let Some(a)=self.annots.get(&page).and_then(|v|v.get(i)).cloned() else {return};
            if a.kind==AnnoKind::Text(text.into()) {return;}a
        } else {Anno {rects:vec![(x,y,18.,18.)],color:ink("yellow"),..Default::default()}};
        a.kind=AnnoKind::Text(text.into());
        self.checkpoint();if let Some(i)=index {self.remove_annotation_inner(page,i);}
        self.push_annotation(page,a);self.annotation_changed(cx);self.annotations_open=true;
    }
    pub(super) fn annotation_marks(&self,page:usize,z:f32,cx:&mut Context<Self>)->Vec<AnyElement> {
        let mut annots=self.annots.get(&page).cloned().unwrap_or_default();
        if let Some((p,points))=&self.stroke && *p==page && let Some(a)=stroke_annotation(points.clone()) {annots.push(a);}
        let mut out=vec![];
        for (i,a) in annots.iter().enumerate() {
            if let AnnoKind::Text(_) = &a.kind && let Some(&(x,y,w,h))=a.rects.first() {
                out.push(div().id(SharedString::from(format!("pdf-note-{page}-{i}"))).absolute().left(px(x*z)).top(px(y*z)).w(px(w*z)).h(px(h*z)).cursor_pointer().bg(gpui::Rgba {r:a.color[0],g:a.color[1],b:a.color[2],a:1.}).rounded(px(2.)).border_1().border_color(fluent::text_secondary()).flex().items_center().justify_center().child(fluent::icon("comment",(14.*z).min(w*z),fluent::text())).on_mouse_down(MouseButton::Left,cx.listener(move |v,_,window,cx|{cx.stop_propagation();v.open_note(page,Some(i),(x,y),window,cx);})).into_any_element());
            }
        }
        out.insert(0,canvas(|_,_,_|{},move |b,_,window,_| {
            let at=|(x,y):(f32,f32)|point(b.left()+px(x*z),b.top()+px(y*z));
            for a in &annots {
                let c: Hsla=gpui::Rgba {r:a.color[0],g:a.color[1],b:a.color[2],a:if matches!(a.kind,AnnoKind::Highlight) {0.45} else {1.}}.into();
                match &a.kind {
                    AnnoKind::Highlight|AnnoKind::Underline=>{
                        let qs=if a.quads.is_empty() {a.rects.iter().map(|&(x,y,w,h)|[(x,y),(x+w,y),(x,y+h),(x+w,y+h)]).collect()} else {a.quads.clone()};
                        for q in qs {
                            let mut p=if matches!(a.kind,AnnoKind::Highlight) {PathBuilder::fill()} else {PathBuilder::stroke(px(z))};
                            if matches!(a.kind,AnnoKind::Highlight) {p.move_to(at(q[0]));p.line_to(at(q[1]));p.line_to(at(q[3]));p.line_to(at(q[2]));p.close();}
                            else {p.move_to(at(q[2]));p.line_to(at(q[3]));}
                            if let Ok(p)=p.build() {window.paint_path(p,c);}
                        }
                    }
                    AnnoKind::Ink(strokes)=>for s in strokes {
                        let mut p=PathBuilder::stroke(px(2.*z));
                        for (i,&v) in s.iter().enumerate() {if i==0 {p.move_to(at(v));} else {p.line_to(at(v));}}
                        if let Ok(p)=p.build() {window.paint_path(p,c);}
                    },
                    AnnoKind::Text(_)=>{}
                }
            }
        }).absolute().top_0().left_0().size_full().into_any_element());out
    }
    pub(super) fn annotation_panel(&self,cx:&mut Context<Self>)->Option<AnyElement> {
        if !self.annotations_open {return None;}
        let mut rows=vec![];
        for (vix,(page,_,_)) in self.vis().into_iter().enumerate() {
            for (index,a) in self.annots.get(&page).into_iter().flatten().enumerate() {
                let label=match &a.kind {AnnoKind::Highlight=>crate::settings::tr("高亮","Highlight"),AnnoKind::Underline=>crate::settings::tr("下划线","Underline"),AnnoKind::Text(_)=>crate::settings::tr("便签","Note"),AnnoKind::Ink(_)=>crate::settings::tr("手绘","Ink")};
                let text=if let AnnoKind::Text(t)=&a.kind {t.clone()} else {label.to_string()};
                let swatch=gpui::Rgba {r:a.color[0],g:a.color[1],b:a.color[2],a:1.};
                rows.push(div().id(SharedString::from(format!("pdf-anno-row-{page}-{index}"))).mx(px(8.)).px(px(8.)).py(px(8.)).rounded(px(4.)).hover(|s|s.bg(fluent::hover())).flex().flex_col().gap(px(4.))
                    .child(div().id(("pdf-anno-go",page*100000+index)).cursor_pointer().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(div().size(px(10.)).rounded(px(2.)).bg(swatch)).child(crate::localized_format!("第 {} 页 · {}","Page {} · {}",vix+1,label)).on_click(cx.listener(move |v,_,_,cx|v.go(vix,cx))))
                    .child(div().text_size(px(13.)).text_color(fluent::text()).whitespace_normal().child(text))
                    .child(div().flex().gap(px(2.)).ml(px(-8.)).when(matches!(a.kind,AnnoKind::Text(_)),|d|d.child(crate::fd::subtle(("pdf-note-edit",page*100000+index),"edit",crate::settings::tr("编辑","Edit")).on_click(cx.listener(move |v,_,w,cx|v.open_note(page,Some(index),(0.,0.),w,cx))))).child(crate::fd::subtle(("pdf-anno-delete",page*100000+index),"delete",crate::settings::tr("删除","Delete")).on_click(cx.listener(move |v,_,_,cx|v.delete_annotation(page,index,cx))))).into_any_element());
            }
        }
        if rows.is_empty() {rows.push(div().px(px(16.)).child(crate::fd::hint(crate::settings::tr("还没有批注。用「批注」选项卡里的高亮、下划线、便签或手绘添加。","No annotations yet. Add highlights, underlines, notes or ink from the Annotate tab."))).into_any_element());}
        Some(div().id("pdf-annotations").w(px(PANEL_W)).h_full().flex_none().overflow_y_scroll().bg(fluent::surface()).border_l_1().border_color(fluent::divider()).text_color(fluent::text()).child(div().h(px(44.)).px(px(16.)).flex().items_center().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(crate::settings::tr("批注","Annotations"))).children(rows).into_any_element())
    }
    pub(super) fn outline_panel(&self,cx:&mut Context<Self>)->Option<AnyElement> {
        if !self.outline_open {return None;}
        fn flatten(bs:&[pureoffice_pdf::Bookmark],depth:usize,rows:&mut Vec<(String,Option<usize>,usize)>) {for b in bs {rows.push((b.title.clone(),b.page,depth));flatten(&b.children,depth+1,rows);}}
        let mut entries=vec![];flatten(&self.bookmarks,0,&mut entries);
        let vis=self.vis();let mut rows=vec![];
        for (i,(title,page,depth)) in entries.into_iter().enumerate() {
            let target=page.and_then(|p|vis.iter().position(|v|v.0==p));
            rows.push(div().id(("pdf-outline",i)).mx(px(6.)).rounded(px(4.)).py(px(6.)).pr(px(8.)).pl(px(8.+depth.min(6) as f32*14.)).text_size(px(13.)).text_color(if target.is_some() {fluent::text()} else {fluent::text_secondary()}).when_some(target,|d,at|d.cursor_pointer().hover(|s|s.bg(fluent::hover())).on_click(cx.listener(move |v,_,_,cx|v.go(at,cx)))).child(title).into_any_element());
        }
        if rows.is_empty() {rows.push(div().px(px(16.)).child(crate::fd::hint(crate::settings::tr("这个 PDF 没有目录书签","This PDF has no outline bookmarks"))).into_any_element());}
        Some(div().id("pdf-outline-rail").w(px(RAIL_W)).h_full().flex_none().overflow_y_scroll().bg(fluent::window_bg()).border_r_1().border_color(fluent::divider()).text_color(fluent::text()).child(div().h(px(44.)).px(px(16.)).flex().items_center().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(crate::settings::tr("目录","Outline"))).children(rows).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{rotate, stroke_annotation};
    use pureoffice_pdf::{Anno, AnnoKind};
    #[test]
    fn pdf_annotation_rotation_keeps_quad_edges_and_ink_points() {
        let mut a=Anno {rects:vec![(10.,20.,30.,8.)],kind:AnnoKind::Underline,..Default::default()};
        rotate(&mut a,90,100.,200.);
        assert_eq!(a.rects,vec![(172.,10.,8.,30.)]);assert_eq!((a.quads[0][2],a.quads[0][3]),((172.,10.),(172.,40.)));
        rotate(&mut a,270,200.,100.);assert_eq!(a.rects,vec![(10.,20.,30.,8.)]);
        let mut a=stroke_annotation(vec![(10.,20.),(30.,40.)]).unwrap();let original=a.clone();
        rotate(&mut a,90,100.,200.);rotate(&mut a,270,200.,100.);assert_eq!(a,original);
        assert!(stroke_annotation(vec![(10.,20.)]).is_none());
    }
}
