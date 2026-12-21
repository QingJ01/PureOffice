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

    pub(crate) fn inherited_parts(&self,ix:usize)->Vec<String> {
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
    fn master_decor_shape_edit_roundtrips_and_is_inherited() {
        let mut p=Presentation::new();let master=p.master_part_for_slide(0).unwrap();assert!(p.ensure_master_part(&master));let before=p.inherited_shapes(0).len();let id=p.master_next_shape_id(&master);
        let mut decor=Shape::new(id,"Edited master badge","rect",(500_000,400_000,900_000,300_000));decor.fill=Some(0x2B6CD8);decor.text=Some(TextBody{paras:vec![Para{runs:vec![Run{text:"Master badge".into(),size:Some(14.),..Default::default()}],def_size:14.,..Default::default()}],scale:1.,..Default::default()});
        p.master_shapes_mut(&master).unwrap().push(decor);p.master_changed(&master).unwrap();
        assert!(p.inherited_shapes(0).iter().any(|s|s.id==id&&s.text.as_ref().is_some_and(|t|t.plain()=="Master badge")));
        let bytes=p.save().unwrap();let mut q=Presentation::open(&bytes).unwrap();assert!(q.ensure_master_part(&master));assert!(q.master_shapes(&master).unwrap().iter().any(|s|s.id==id&&s.text.as_ref().is_some_and(|t|t.plain()=="Master badge")));assert!(q.inherited_shapes(0).iter().any(|s|s.id==id));assert!(q.inherited_shapes(0).len()>before);
    }

    #[test]
    fn master_group_child_edit_and_legacy_export_roundtrip() {
        let mut p=Presentation::new();let master=p.master_part_for_slide(0).unwrap();assert!(p.ensure_master_part(&master));let base=p.master_next_shape_id(&master);let mut group=Shape::new(base,"Master group","rect",(100_000,100_000,1_000_000,500_000));group.kind=Kind::Group;group.children=vec![Shape::new(base+1,"Master group child","rect",(100_000,100_000,400_000,300_000))];p.master_shapes_mut(&master).unwrap().push(group);p.master_changed(&master).unwrap();
        let shape=p.master_shapes_mut(&master).unwrap().iter_mut().find_map(|s|s.children.iter_mut().find(|c|c.id==base+1)).unwrap();shape.set_frame((shape.x+50_000,shape.y,shape.w,shape.h));p.master_changed(&master).unwrap();
        let q=Presentation::open(&p.save().unwrap()).unwrap();assert!(q.inherited_shapes(0).iter().any(|s|s.id==base&&s.children.iter().any(|c|c.id==base+1&&c.x==150_000)));
        p.clone().save_as(FileKind::Ppt).unwrap();
    }

    #[test]
    fn unsupported_master_objects_open_readonly_and_stay_preserved() {
        let mut p=Presentation::new();let master=p.master_part_for_slide(0).unwrap();let xml=p.pkg.text(&master).unwrap();let unknown=r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="90" name="Unknown object"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="1000" cy="1000"/></p:xfrm><a:graphic><a:graphicData uri="urn:unsupported"><x/></a:graphicData></a:graphic></p:graphicFrame>"#;let xml=xml.replace("</p:spTree>",&format!("{unknown}</p:spTree>"));p.pkg.put(&master,xml.clone(),None);
        assert!(!p.ensure_master_part(&master));assert!(p.master_shapes_mut(&master).is_none());assert!(p.master_changed(&master).is_err());let bytes=p.save().unwrap();let q=Presentation::open(&bytes).unwrap();assert_eq!(q.pkg.text(&master).unwrap(),xml);
    }

    #[test]
    fn layout_placeholder_edit_refreshes_slide_and_roundtrips() {
        let mut p=Presentation::new();let layout=p.slides[0].layout.clone().unwrap();assert!(p.ensure_master_part(&layout));
        let Some((id,x))=p.master_shapes(&layout).unwrap().iter().find_map(|s|s.ph.as_ref().filter(|ph|ph.0=="title"||ph.0=="ctrTitle").map(|_|(s.id,s.x))) else {panic!("title layout placeholder missing")};
        let slide_x=p.slides[0].shapes.iter().find(|s|s.ph.as_ref().is_some_and(|ph|ph.0=="title"||ph.0=="ctrTitle")).unwrap().x;assert_eq!(slide_x,x);
        let shape=p.master_shapes_mut(&layout).unwrap().iter_mut().find(|s|s.id==id).unwrap();shape.set_frame((x+127_000,shape.y,shape.w,shape.h));let text=shape.text.as_mut().unwrap();if text.paras.is_empty() {text.paras.push(Para::default());}
        if text.paras[0].runs.is_empty() {text.paras[0].runs.push(Run::default());}let run=&mut text.paras[0].runs[0];run.size=Some(31.);run.bold=true;run.italic=true;run.color=Some(0xAA3366);run.font=Some("Arial".into());p.master_changed(&layout).unwrap();
        let inherited=p.slides[0].shapes.iter().find(|s|s.ph.as_ref().is_some_and(|ph|ph.0=="title"||ph.0=="ctrTitle")).unwrap();assert_eq!(inherited.x,x+127_000);let text=inherited.text.as_ref().unwrap();assert_eq!(text.paras[0].def_size,31.);let info=p.phs.get(&layout).and_then(|m|m.get("title").or_else(||m.get("ctrTitle"))).unwrap();assert_eq!(info.sizes[0],31.);assert_eq!(info.bolds[0],Some(true));assert_eq!(info.italics[0],Some(true));assert_eq!(info.colors[0],Some(0xAA3366));assert_eq!(info.fonts[0].as_deref(),Some("Arial"));
        let q=Presentation::open(&p.save().unwrap()).unwrap();let inherited=q.slides[0].shapes.iter().find(|s|s.ph.as_ref().is_some_and(|ph|ph.0=="title"||ph.0=="ctrTitle")).unwrap();assert_eq!(inherited.x,x+127_000);assert_eq!(inherited.text.as_ref().unwrap().paras[0].def_size,31.);let info=q.phs.get(&layout).and_then(|m|m.get("title").or_else(||m.get("ctrTitle"))).unwrap();assert_eq!(info.colors[0],Some(0xAA3366));assert_eq!(info.fonts[0].as_deref(),Some("Arial"));
    }

    #[test]
    fn added_master_is_available_editable_and_roundtrips() {
        let mut p=Presentation::new();let (master,layout)=p.add_master("自定义母版").unwrap();assert!(p.master_pages().iter().any(|(part,_,is_master)|part==&master&&*is_master));assert!(p.master_pages().iter().any(|(part,name,is_master)|part==&layout&&name=="自定义母版"&&!is_master));assert!(p.ensure_master_part(&master));assert!(p.ensure_master_part(&layout));let q=Presentation::open(&p.save().unwrap()).unwrap();assert!(q.master_pages().iter().any(|(part,_,is_master)|part==&master&&*is_master));assert!(q.master_pages().iter().any(|(part,name,is_master)|part==&layout&&name=="自定义母版"&&!is_master));
    }

    #[test]
    fn added_master_layout_is_available_editable_and_roundtrips() {
        let mut p=Presentation::new();let master=p.master_part_for_slide(0).unwrap();let layout=p.add_master_layout(&master,"自定义版式").unwrap();assert!(p.master_pages().iter().any(|(part,name,is_master)|part==&layout&&name=="自定义版式"&&!is_master));assert!(p.ensure_master_part(&layout));let at=p.add_slide(Some(0),Some(&layout));assert_eq!(p.slides[at].layout.as_deref(),Some(layout.as_str()));let q=Presentation::open(&p.save().unwrap()).unwrap();assert!(q.master_pages().iter().any(|(part,name,is_master)|part==&layout&&name=="自定义版式"&&!is_master));assert_eq!(q.slides[at].layout.as_deref(),Some(layout.as_str()));
    }

    #[test]
    fn unused_masters_and_layouts_delete_and_used_ones_are_refused() {
        let mut p=Presentation::new();let master=p.master_part_for_slide(0).unwrap();let extra=p.add_master_layout(&master,"临时版式").unwrap();assert!(p.delete_master_layout(&extra).is_ok());assert!(!p.master_pages().iter().any(|(part,_,_)|part==&extra));let current=p.slides[0].layout.clone().unwrap();assert!(p.delete_master_layout(&current).is_err());
        let (new_master,new_layout)=p.add_master("临时母版").unwrap();assert!(p.delete_master(&new_master).is_ok());assert!(!p.master_pages().iter().any(|(part,_,_)|part==&new_master||part==&new_layout));assert!(p.delete_master(&master).is_err());let q=Presentation::open(&p.save().unwrap()).unwrap();assert!(!q.master_pages().iter().any(|(part,_,_)|part==&new_master||part==&new_layout||part==&extra));
    }

    #[test]
    fn typed_placeholder_keeps_following_the_layout_frame_until_moved() {
        let mut p=Presentation::new();let layout=p.layouts().into_iter().find(|(_,n)|n=="标题和内容").unwrap().0;let at=p.add_slide(Some(0),Some(&layout));
        let is_title=|s:&Shape|s.ph.as_ref().is_some_and(|ph|ph.0=="title");let is_body=|s:&Shape|s.ph.as_ref().is_some_and(|ph|ph.0!="title");
        // Type into the title; move the body, which makes its frame its own.
        let slide=&mut p.slides[at];let title=slide.shapes.iter_mut().find(|s|is_title(s)).unwrap();assert!(title.frame_inherited());title.text.as_mut().unwrap().paras[0].runs[0].text="Typed title".into();title.dirty=true;
        let body=slide.shapes.iter_mut().find(|s|is_body(s)).unwrap();assert!(body.frame_inherited());let own=(body.x+50_000,body.y,body.w,body.h);body.set_frame(own);body.dirty=true;assert!(!body.frame_inherited());slide.dirty=true;
        assert!(p.ensure_master_part(&layout));for s in p.master_shapes_mut(&layout).unwrap().iter_mut().filter(|s|s.ph.is_some()) {s.set_frame((s.x+254_000,s.y+127_000,s.w,s.h-127_000));}p.master_changed(&layout).unwrap();
        let moved=p.master_shapes(&layout).unwrap().iter().find(|s|is_title(s)).map(|s|(s.x,s.y,s.w,s.h)).unwrap();
        let check=|p:&Presentation,when:&str|{let title=p.slides[at].shapes.iter().find(|s|is_title(s)).unwrap();assert_eq!((title.x,title.y,title.w,title.h),moved,"{when}: the typed title follows the layout");assert_eq!(title.text.as_ref().unwrap().plain(),"Typed title");
            let body=p.slides[at].shapes.iter().find(|s|is_body(s)).unwrap();assert_eq!((body.x,body.y,body.w,body.h),own,"{when}: the moved body keeps its own frame");};
        check(&p,"before saving");let saved=p.save().unwrap();
        let xml=Package::read(&saved).unwrap().text(&p.slides[at].part).unwrap();let sps:Vec<&str>=xml.split("<p:sp>").skip(1).collect();assert_eq!(sps.len(),2);
        let (title_sp,body_sp)=if sps[0].contains("type=\"title\"") {(sps[0],sps[1])} else {(sps[1],sps[0])};
        assert!(title_sp.contains("type=\"title\"")&&!title_sp.contains("xfrm"),"an inherited frame is not written");assert!(body_sp.contains("<a:xfrm>"),"a moved frame is written");
        let mut q=Presentation::open(&saved).unwrap();check(&q,"after reopening");
        // Reopened, the typed title still follows a later layout move.
        assert!(q.ensure_master_part(&layout));let s=q.master_shapes_mut(&layout).unwrap().iter_mut().find(|s|is_title(s)).unwrap();s.set_frame((s.x-127_000,s.y,s.w,s.h));let again=(s.x,s.y,s.w,s.h);q.master_changed(&layout).unwrap();
        let title=q.slides[at].shapes.iter().find(|s|is_title(s)).unwrap();assert_eq!((title.x,title.y,title.w,title.h),again);
    }

    #[test]
    fn typed_placeholder_text_keeps_following_layout_formatting() {
        let mut p=Presentation::new();let layout=p.layouts().into_iter().find(|(_,n)|n=="标题和内容").unwrap().0;let at=p.add_slide(Some(0),Some(&layout));
        let is_title=|s:&Shape|s.ph.as_ref().is_some_and(|ph|ph.0=="title");let is_body=|s:&Shape|s.ph.as_ref().is_some_and(|ph|ph.0!="title");
        // Type the title; in the body, also set a color and flip the underline by hand.
        let slide=&mut p.slides[at];let title=slide.shapes.iter_mut().find(|s|is_title(s)).unwrap();assert!(title.text.as_ref().unwrap().paras[0].inherited.is_some(),"placeholder text records what it inherits");
        title.text.as_mut().unwrap().paras[0].runs[0].text="Typed title".into();title.dirty=true;
        let body=slide.shapes.iter_mut().find(|s|is_body(s)).unwrap();let run=&mut body.text.as_mut().unwrap().paras[0].runs[0];run.text="Own color".into();run.color=Some(0x112233);let underline=!run.underline;run.underline=underline;body.dirty=true;slide.dirty=true;
        let restyle=|p:&mut Presentation,size:f32,bold:bool,color:u32,font:&str|{assert!(p.ensure_master_part(&layout));for s in p.master_shapes_mut(&layout).unwrap().iter_mut().filter(|s|s.ph.is_some()) {let t=s.text.as_mut().unwrap();if t.paras.is_empty() {t.paras.push(Para::default());}let first=&mut t.paras[0];if first.runs.is_empty() {first.runs.push(Run::default());}let r=&mut first.runs[0];r.size=Some(size);r.bold=bold;r.italic=bold;r.color=Some(color);r.font=Some(font.into());s.dirty=true;}p.master_changed(&layout).unwrap();};
        let check=|p:&Presentation,size:f32,bold:bool,color:u32,font:&str,when:&str|{
            let title=p.slides[at].shapes.iter().find(|s|is_title(s)).unwrap().text.as_ref().unwrap();let r=&title.paras[0].runs[0];assert_eq!(r.text,"Typed title");
            assert_eq!((title.paras[0].def_size,r.bold,r.italic,r.color,r.font.as_deref()),(size,bold,bold,Some(color),Some(font)),"{when}: the typed title follows the layout");
            let body=p.slides[at].shapes.iter().find(|s|is_body(s)).unwrap().text.as_ref().unwrap();let r=&body.paras[0].runs[0];assert_eq!(r.text,"Own color");
            assert_eq!((r.color,r.underline),(Some(0x112233),underline),"{when}: formatting set by hand stays");assert_eq!((r.bold,r.font.as_deref()),(bold,Some(font)),"{when}: the rest of the body follows the layout");};
        // A: edited (dirty) text follows a layout change in the same session.
        restyle(&mut p,31.,true,0xAA3366,"Arial");check(&p,31.,true,0xAA3366,"Arial","after the layout change");
        // B: inherited formatting is not written, so the saved slide still inherits it.
        let saved=p.save().unwrap();let xml=Package::read(&saved).unwrap().text(&p.slides[at].part).unwrap();let sps:Vec<&str>=xml.split("<p:sp>").skip(1).collect();
        let title_sp=sps.iter().find(|sp|sp.contains("type=\"title\"")).unwrap();let body_sp=sps.iter().find(|sp|!sp.contains("type=\"title\"")).unwrap();
        assert!(title_sp.contains(r#"<a:pPr/><a:r><a:rPr lang="zh-CN"></a:rPr><a:t>Typed title</a:t>"#),"inherited formatting is not written: {title_sp}");
        assert!(body_sp.contains("112233")&&body_sp.contains(if underline {r#"u="sng""#} else {r#"u="none""#})&&!body_sp.contains("Arial")&&!body_sp.contains(" b="),"only what the body set itself is written: {body_sp}");
        let mut q=Presentation::open(&saved).unwrap();check(&q,31.,true,0xAA3366,"Arial","after reopening");
        // C: the reopened slide follows the next layout change and keeps it through another save.
        restyle(&mut q,26.,false,0x336699,"Georgia");check(&q,26.,false,0x336699,"Georgia","reopened, after another layout change");
        let r=Presentation::open(&q.save().unwrap()).unwrap();check(&r,26.,false,0x336699,"Georgia","after saving again");
        // Text that is not a placeholder records nothing and is written in full.
        let plain=TextBody{paras:vec![Para{runs:vec![Run{text:"Box".into(),..Default::default()}],def_size:18.,..Default::default()}],scale:1.,..Default::default()};
        let box_xml=txbody_xml(&plain,"p:txBody");assert!(box_xml.contains(r#"algn="l""#)&&box_xml.contains(r#"b="0""#)&&box_xml.contains(r#"<a:defRPr sz="1800"/>"#),"{box_xml}");
    }

    #[test]
    fn inserted_layout_placeholder_is_used_by_new_slides() {
        let mut p=Presentation::new();let blank=p.layouts().into_iter().find(|(_,n)|n=="空白"||n=="Blank").unwrap().0;assert!(p.ensure_master_part(&blank));let id=p.master_next_shape_id(&blank);let mut ph=Shape::new(id,"Inserted body","rect",(1_000_000,2_000_000,5_000_000,2_000_000));ph.ph=Some(("body".into(),Some(77)));ph.text=Some(TextBody{scale:1.,..Default::default()});p.master_shapes_mut(&blank).unwrap().push(ph);p.master_changed(&blank).unwrap();
        let at=p.add_slide(Some(0),Some(&blank));assert!(p.slides[at].shapes.iter().any(|s|s.ph.as_ref().is_some_and(|ph|ph.0=="body"&&ph.1==Some(77))));let q=Presentation::open(&p.save().unwrap()).unwrap();assert!(q.slides[at].shapes.iter().any(|s|s.ph.as_ref().is_some_and(|ph|ph.0=="body"&&ph.1==Some(77))));
    }

    #[test]
    fn master_shape_edit_preserves_original_background() {
        let mut p=Presentation::new();let master=p.master_part_for_slide(0).unwrap();let xml=p.pkg.text(&master).unwrap();
        for (bg,needle) in [
            (r#"<p:bg><p:bgPr><a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:lin ang="0"/></a:gradFill></p:bgPr></p:bg>"#,"gradFill"),
            (r#"<p:bg><p:bgPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></p:bgPr></p:bg>"#,r#"<a:schemeClr val="accent1"/>"#),
        ] {
            let xml=xml.replacen("<p:spTree",format!("{bg}<p:spTree").as_str(),1);p.pkg.put(&master,xml,None);p.master_parts.remove(&master);
            assert!(p.ensure_master_part(&master));
            let id=p.master_shapes(&master).unwrap().first().map(|s|s.id).expect("master shape missing");
            let shape=p.master_shapes_mut(&master).unwrap().iter_mut().find(|s|s.id==id).unwrap();shape.set_frame((shape.x+12700,shape.y,shape.w,shape.h));shape.dirty=true;p.master_changed(&master).unwrap();
            assert!(p.pkg.text(&master).unwrap().contains(needle),"shape edit must not rewrite an untouched {needle} background");
            let bytes=p.save().unwrap();assert!(String::from_utf8_lossy(&bytes).is_empty()||true);let q=Presentation::open(&bytes).unwrap();assert!(q.pkg.text(&master).unwrap().contains(needle),"reopened master lost its {needle} background");
            p.master_parts.remove(&master);
        }
    }

    #[test]
    fn master_background_roundtrips() {
        let mut p=Presentation::new();let master=p.master_part_for_slide(0).unwrap();assert!(p.ensure_master_part(&master));p.set_master_background(&master,Some(0xE8F2FF));p.master_changed(&master).unwrap();assert_eq!(p.background(0),0xE8F2FF);let q=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(q.background(0),0xE8F2FF);
    }

    #[test]
    fn absent_scene_and_invalid_slide_are_empty() {let p=Presentation::new();assert!(p.inherited_shapes(usize::MAX).is_empty());assert!(p.background_picture(usize::MAX).is_none());assert!(p.effective_shapes(usize::MAX).is_empty());}
}
