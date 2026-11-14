use crate::*;

pub(crate) fn add_rel(pkg:&mut Package,owner:&str,kind:&str,target:&str)->String {let mut rels=pkg.rels(owner);let id=next_rel_id(&rels);rels.push(Rel {id:id.clone(),kind:format!("{REL}/{kind}"),target:target.into(),external:false});pkg.set_rels(owner,&rels);id}

impl Presentation {
    pub(crate) fn insertion_layout(&self,after:Option<usize>)->Option<String> {
        let slide=after.and_then(|i|self.slides.get(i)).or_else(||if after.is_none() {self.slides.last()} else {None})?;let layout=slide.layout.as_ref()?;
        if let Some(main)=crate::ppt::main_layout(self,layout) {return Some(main);}
        let is_title=|part:&str|self.pkg.text(part).and_then(|s|parse(&s)).is_some_and(|r|r.attr("type")==Some("title")||r.path(&["cSld","spTree"]).is_some_and(|t|t.els("sp").any(|s|s.path(&["nvSpPr","nvPr","ph"]).is_some_and(|p|matches!(p.attr("type"),Some("ctrTitle"|"subTitle"))))));
        if is_title(layout)&&let Some(master)=self.master_of(layout) {let choices:Vec<_>=self.pkg.rels(&master).into_iter().filter(|r|r.short_kind()=="slideLayout"&&!r.external&&!is_title(&r.target)&&self.pkg.get(&r.target).is_some()).collect();let body=choices.iter().find(|r|self.pkg.text(&r.target).and_then(|s|parse(&s)).is_some_and(|r|r.path(&["cSld","spTree"]).is_some_and(|t|t.els("sp").any(|s|s.path(&["nvSpPr","nvPr","ph"]).is_some_and(|p|matches!(p.attr("type"),None|Some("body"|"obj")))))));if let Some(r)=body.or(choices.first()) {return Some(r.target.clone());}}
        Some(layout.clone())
    }

    fn inherited_parts(&self,ix:usize)->Vec<String> {
        let Some(s)=self.slides.get(ix) else {return vec![];};let layout=s.layout.clone();let master=layout.as_deref().and_then(|l|self.master_of(l));master.into_iter().chain(layout).collect()
    }
    pub fn inherited_shapes(&self,ix:usize)->Vec<Shape> {
        let Some(s)=self.slides.get(ix) else {return vec![];};let root=parse(&s.src);if root.as_ref().is_some_and(|r|matches!(r.attr("showMasterSp"),Some("0"|"false"))) {return vec![];}
        let parts=self.inherited_parts(ix);let hide_master=parts.last().and_then(|l|self.pkg.text(l)).and_then(|x|parse(&x)).is_some_and(|r|matches!(r.attr("showMasterSp"),Some("0"|"false")));
        let mut out=vec![];for (i,part) in parts.iter().enumerate() {if hide_master&&i==0&&parts.len()>1 {continue;}let Some(src)=self.pkg.text(part) else {continue;};let Some(root)=parse(&src) else {continue;};let ctx=Ctx {theme:&self.theme,layout:None,master:None,styles:None,rels:self.pkg.rels(part),pkg:&self.pkg};
            if let Some(tree)=root.path(&["cSld","spTree"]) {for e in &tree.kids {if let Some(shape)=read_shape(e,&src,&ctx)&&shape.ph.is_none() {out.push(shape);}}}
        }out
    }
    pub fn background_picture(&self,ix:usize)->Option<Shape> {
        let slide=self.slides.get(ix)?;if slide.bg.is_some() {return None;}let parts=std::iter::once(slide.part.clone()).chain(self.inherited_parts(ix).into_iter().rev());
        for part in parts {let src=if part==slide.part {slide.src.clone()} else {self.pkg.text(&part).unwrap_or_default()};let Some(root)=parse(&src) else {continue;};let Some(bg)=root.path(&["cSld","bg"]) else {continue;};let id=bg.find("blip").and_then(|b|b.attr("r:embed"))?;let rel=self.pkg.rels(&part).into_iter().find(|r|r.id==id&&!r.external)?;let mut s=Shape::new(0,"Background","rect",(0,0,self.size.0,self.size.1));s.kind=Kind::Picture;s.image=Some(rel.target);return Some(s);
        }None
    }
    pub fn effective_shapes(&self,ix:usize)->Vec<Shape> {
        let mut out=self.background_picture(ix).into_iter().collect::<Vec<_>>();out.extend(self.inherited_shapes(ix));if let Some(s)=self.slides.get(ix) {out.extend(s.shapes.clone());}out
    }
    pub(crate) fn install_master(&mut self,key:u32,shapes:&[Shape],background:&str,rels:&[Rel],styles:&str)->String {
        let master_id=self.pkg.text(&self.main).and_then(|x|parse(&x)).and_then(|r|r.el("sldMasterIdLst").map(|l|l.els("sldMasterId").filter_map(|e|e.int("id")).max().unwrap_or(2147483648)+1)).unwrap_or(2147483649);
        let master=format!("ppt/slideMasters/legacyMaster{key}.xml");let layout=format!("ppt/slideLayouts/legacyLayout{key}.xml");let tree:String=shapes.iter().map(shape_xml).collect();let group="<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>";
        self.pkg.put(&master,format!("<p:sldMaster {NS}><p:cSld>{background}<p:spTree>{group}{tree}</p:spTree></p:cSld><p:clrMap accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" bg1=\"lt1\" bg2=\"lt2\" tx1=\"dk1\" tx2=\"dk2\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"{}\" r:id=\"layout\"/></p:sldLayoutIdLst>{styles}</p:sldMaster>",master_id),Some("application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"));
        self.pkg.put(&layout,format!("<p:sldLayout {NS} type=\"blank\" preserve=\"1\"><p:cSld name=\"Legacy master {key}\"><p:spTree>{group}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"),Some("application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"));
        let theme=self.pkg.rels(&self.main).into_iter().find(|r|r.short_kind()=="theme").map(|r|r.target).unwrap_or_else(||"ppt/theme/theme1.xml".into());let mut mr=rels.to_vec();mr.push(Rel {id:"layout".into(),kind:format!("{REL}/slideLayout"),target:layout.clone(),external:false});mr.push(Rel {id:"theme".into(),kind:format!("{REL}/theme"),target:theme,external:false});self.pkg.set_rels(&master,&mr);self.pkg.set_rels(&layout,&[Rel {id:"master".into(),kind:format!("{REL}/slideMaster"),target:master.clone(),external:false}]);
        let id=add_rel(&mut self.pkg,&self.main,"slideMaster",&master);if let Some(src)=self.pkg.text(&self.main) {let item=format!("<p:sldMasterId id=\"{}\" r:id=\"{id}\"/>",master_id);let src=if src.contains("</p:sldMasterIdLst>") {src.replace("</p:sldMasterIdLst>",&format!("{item}</p:sldMasterIdLst>"))} else {src.replace("<p:sldIdLst",&format!("<p:sldMasterIdLst>{item}</p:sldMasterIdLst><p:sldIdLst"))};self.pkg.put(&self.main,src,None);}
        self.load_phs(&master);self.load_phs(&layout);layout
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_second_master_keeps_artwork_background_and_empty_title_style() {
        let mut p=Presentation::new();let first=p.slides[0].layout.clone().unwrap();let original=p.master_of(&first).unwrap();let body=p.layouts().into_iter().find(|(_,n)|n=="标题和内容").unwrap().0;let master="ppt/slideMasters/nativeSecond.xml";let layout="ppt/slideLayouts/nativeBody.xml";let title="ppt/slideLayouts/nativeTitle.xml";
        let mut xml=p.pkg.text(&original).unwrap();let root=parse(&xml).unwrap();let bg=root.path(&["cSld","bg"]).unwrap();xml.replace_range(bg.span.0..bg.span.1,"<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"E8F2FF\"/></a:solidFill></p:bgPr></p:bg>");let root=parse(&xml).unwrap();let ids=root.el("sldLayoutIdLst").unwrap();xml.replace_range(ids.span.0..ids.span.1,"<p:sldLayoutIdLst><p:sldLayoutId id=\"2147483690\" r:id=\"body\"/><p:sldLayoutId id=\"2147483691\" r:id=\"title\"/></p:sldLayoutIdLst>");let mut decor=Shape::new(90,"Native master decor","rect",(127000,254000,381000,508000));decor.fill=Some(0x123456);let root=parse(&xml).unwrap();let tree=root.path(&["cSld","spTree"]).unwrap();xml.replace_range(tree.span.0..tree.span.1,&format!("<p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{}</p:spTree>",shape_xml(&decor)));xml=xml.replace("sz=\"4400\"","sz=\"4000\" b=\"1\"").replace("<a:schemeClr val=\"tx1\"/>","<a:srgbClr val=\"FF0000\"/>");p.pkg.put(master,xml,Some("application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"));
        let mut rels:Vec<_>=p.pkg.rels(&original).into_iter().filter(|r|r.short_kind()!="slideLayout").collect();for (id,target,source) in [("body",layout,body.as_str()),("title",title,first.as_str())] {p.pkg.put(target,p.pkg.text(source).unwrap(),Some("application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"));p.pkg.set_rels(target,&[Rel {id:"master".into(),kind:format!("{REL}/slideMaster"),target:master.into(),external:false}]);rels.push(Rel {id:id.into(),kind:format!("{REL}/slideLayout"),target:target.into(),external:false});}p.pkg.set_rels(master,&rels);let rid=add_rel(&mut p.pkg,&p.main.clone(),"slideMaster",master);let xml=p.pkg.text(&p.main).unwrap().replace("</p:sldMasterIdLst>",&format!("<p:sldMasterId id=\"2147483650\" r:id=\"{rid}\"/></p:sldMasterIdLst>"));p.pkg.put(&p.main.clone(),xml,None);
        let current=p.add_slide(Some(0),Some(layout));let next=p.add_slide(Some(current),None);assert_eq!(p.slides[next].layout.as_deref(),Some(layout));let title_slide=p.add_slide(Some(next),Some(title));let following=p.add_slide(Some(title_slide),None);assert_eq!(p.slides[following].layout.as_deref(),Some(layout));
        for i in [next,following] {assert_eq!(p.background(i),0xE8F2FF);assert_eq!(p.inherited_shapes(i).len(),1);let title=p.slides[i].shapes.iter().find(|s|s.ph.as_ref().is_some_and(|p|p.0=="title")).unwrap();let t=title.text.as_ref().unwrap();assert!(t.plain().is_empty());assert_eq!(t.paras[0].def_size,40.);assert!(t.paras[0].runs[0].bold);assert_eq!(t.paras[0].runs[0].color,Some(0xFF0000));}
        let copy=p.duplicate_slide(next);assert_eq!(p.slides[copy].layout.as_deref(),Some(layout));let q=Presentation::open(&p.save().unwrap()).unwrap();for i in [next,copy] {assert_eq!(q.slides[i].layout.as_deref(),Some(layout));assert_eq!(q.background(i),0xE8F2FF);assert_eq!(q.inherited_shapes(i).len(),1);}
    }
    #[test]
    fn native_new_slide_uses_current_layout_title_body_and_default_fallback() {
        let mut p=Presentation::new();let layouts=p.layouts();let body=layouts.iter().find(|(_,name)|name=="标题和内容").unwrap().0.clone();let title=p.slides[0].layout.clone().unwrap();let at=p.add_slide(Some(0),None);assert_eq!(p.slides[at].layout.as_deref(),Some(body.as_str()));assert!(p.slides[at].shapes.iter().all(|s|s.text.as_ref().is_some_and(|t|t.plain().is_empty())));
        let other=layouts.iter().find(|(_,name)|name=="空白").unwrap().0.clone();let blank=p.add_slide(Some(at),Some(&other));assert!(p.slides[blank].shapes.is_empty());let next=p.add_slide(Some(blank),None);assert_eq!(p.slides[next].layout.as_deref(),Some(other.as_str()));assert!(p.slides[next].shapes.is_empty());let explicit=p.add_slide(Some(next),Some(&title));assert_eq!(p.slides[explicit].layout.as_deref(),Some(title.as_str()));
        let master=p.master_of(&body).unwrap();let custom="ppt/slideLayouts/currentBody.xml";let xml=p.pkg.text(&body).unwrap().replace("标题和内容","Custom current");p.pkg.put(custom,xml,Some("application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"));p.pkg.set_rels(custom,&[Rel {id:"master".into(),kind:format!("{REL}/slideMaster"),target:master.clone(),external:false}]);let rid=add_rel(&mut p.pkg,&master,"slideLayout",custom);let xml=p.pkg.text(&master).unwrap().replace("</p:sldLayoutIdLst>",&format!("<p:sldLayoutId id=\"2147483801\" r:id=\"{rid}\"/></p:sldLayoutIdLst>"));p.pkg.put(&master,xml,None);let current=p.add_slide(Some(explicit),Some(custom));let next=p.add_slide(Some(current),None);assert_eq!(p.slides[next].layout.as_deref(),Some(custom));let copy=p.duplicate_slide(next);assert_eq!(p.slides[copy].layout,p.slides[next].layout);let q=Presentation::open(&p.clone().save().unwrap()).unwrap();assert_eq!(q.slides[next].layout.as_deref(),Some(custom));assert_eq!(q.slides[copy].layout,q.slides[next].layout);
        p.slides[0].layout=None;let at=p.add_slide(Some(0),None);assert_eq!(p.slides[at].layout.as_deref(),Some(body.as_str()));assert!(p.add_slide(Some(usize::MAX-1),None)<p.slides.len());
    }
    #[test]
    fn absent_scene_and_invalid_slide_are_empty() {let p=Presentation::new();assert!(p.inherited_shapes(usize::MAX).is_empty());assert!(p.background_picture(usize::MAX).is_none());assert!(p.effective_shapes(usize::MAX).is_empty());}
}
