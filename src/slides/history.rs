use pureoffice_slides::Presentation;

pub(super) fn command_allowed(showing:bool,editing:bool,input_focused:bool,modal:bool)->bool {
    !showing&&!editing&&!input_focused&&!modal
}

pub(super) fn record(undo:&mut Vec<Presentation>,redo:&mut Vec<Presentation>,presentation:&Presentation) {
    undo.push(presentation.clone());
    if undo.len()>100 { undo.remove(0); }
    redo.clear();
}

pub(super) fn undo(undo:&mut Vec<Presentation>,redo:&mut Vec<Presentation>,presentation:&mut Presentation)->bool {
    if let Some(previous)=undo.pop() { redo.push(std::mem::replace(presentation,previous)); true } else { false }
}

pub(super) fn redo(undo:&mut Vec<Presentation>,redo:&mut Vec<Presentation>,presentation:&mut Presentation)->bool {
    if let Some(next)=redo.pop() { undo.push(std::mem::replace(presentation,next)); true } else { false }
}

#[cfg(test)]
mod tests {
    use super::{record,redo,undo,command_allowed};
    use pureoffice_slides::Presentation;

    #[test]
    fn foreign_text_history_snapshots_survive_save_undo_redo() {
        let fixture=include_bytes!("../../crates/slides/tests/fixtures/foreign-smartart-text.pptx");
        let mut presentation=Presentation::open(fixture).unwrap();
        let (mut undo_stack,mut redo_stack)=(Vec::new(),Vec::new());
        record(&mut undo_stack,&mut redo_stack,&presentation);
        presentation.slides[0].shapes.iter_mut().find(|shape|shape.diagram_parts.is_some()).unwrap().set_foreign_smartart_text("Undoable & text\nBeta\nGamma").unwrap();
        presentation.slides[0].dirty=true;
        let recovery=Presentation::open(&presentation.save().unwrap()).unwrap();
        assert_eq!(recovery.slides[0].shapes.iter().find_map(|shape|shape.diagram_parts.as_ref()?.foreign_text.as_ref().map(|text|text.text())).unwrap(),"Undoable & text\nBeta\nGamma");

        assert!(undo(&mut undo_stack,&mut redo_stack,&mut presentation));
        let undone=Presentation::open(&presentation.save().unwrap()).unwrap();
        assert_eq!(undone.slides[0].shapes.iter().find_map(|shape|shape.diagram_parts.as_ref()?.foreign_text.as_ref().map(|text|text.text())).unwrap(),"Alpha\nBeta\nGamma");

        assert!(redo(&mut undo_stack,&mut redo_stack,&mut presentation));
        let redone=Presentation::open(&presentation.save().unwrap()).unwrap();
        assert_eq!(redone.slides[0].shapes.iter().find_map(|shape|shape.diagram_parts.as_ref()?.foreign_text.as_ref().map(|text|text.text())).unwrap(),"Undoable & text\nBeta\nGamma");
        assert!(!undo_stack.is_empty());
        assert!(redo_stack.is_empty());
    }

    #[test]
    fn duplicated_slide_history_restores_three_four_and_preserves_input_focus() {
        let mut presentation=Presentation::new();
        presentation.duplicate_slide(0);
        presentation.duplicate_slide(1);
        assert_eq!(presentation.slides.len(),3);
        let (mut undo_stack,mut redo_stack)=(Vec::new(),Vec::new());
        record(&mut undo_stack,&mut redo_stack,&presentation);
        presentation.duplicate_slide(2);
        assert_eq!(presentation.slides.len(),4);

        assert!(!command_allowed(false,false,true,false));
        assert_eq!(presentation.slides.len(),4);
        assert!(command_allowed(false,false,false,false));
        assert!(undo(&mut undo_stack,&mut redo_stack,&mut presentation));
        assert_eq!(presentation.slides.len(),3);
        assert!(command_allowed(false,false,false,false));
        assert!(redo(&mut undo_stack,&mut redo_stack,&mut presentation));
        assert_eq!(presentation.slides.len(),4);
    }
}
