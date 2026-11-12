use super::OfficeWindow;
use gpui::*;

pub(crate) fn restore_editor_focus(window:&Window,owner:EntityId,cx:&mut App) {
    restore_editor_focus_with_policy(window,owner,true,cx);
}

pub(crate) fn restore_editor_focus_if_orphaned(window:&Window,owner:EntityId,cx:&mut App) {
    restore_editor_focus_with_policy(window,owner,false,cx);
}

fn restore_editor_focus_with_policy(window:&Window,owner:EntityId,explicit:bool,cx:&mut App) {
    window.defer(cx,move |window,cx| {
        if let Some(Some(root))=window.root::<OfficeWindow>() {
            root.update(cx,|shell,cx|shell.restore_document_focus(Some(owner),explicit,window,cx));
        }
    });
}

fn should_restore(owner_matches:bool,blocked:bool,explicit:bool,orphaned:bool) -> bool {
    owner_matches&&!blocked&&(explicit||orphaned)
}

impl OfficeWindow {
    pub(super) fn restore_document_focus(&mut self,owner:Option<EntityId>,explicit:bool,window:&mut Window,cx:&mut Context<Self>) {
        let Some(tab)=self.active_tab() else {return;};
        let matches=owner.is_none_or(|id|id==tab.view.view().entity_id());
        let blocked=self.backstage||self.preview.is_some()||self.about||self.shortcuts||self.confirm_quit||self.new_menu||tab.view.modal_open(cx);
        let orphaned=self.focus.is_focused(window)||!self.focus.contains_focused(window,cx);
        if should_restore(matches,blocked,explicit,orphaned) {
            window.focus(&tab.view.focus_handle(cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::should_restore;

    #[test]
    fn completed_or_cancelled_flow_restores_editor_even_from_live_dialog_handle() {
        for orphaned in [false,true] {assert!(should_restore(true,false,true,orphaned));}
    }

    #[test]
    fn modal_chain_and_inactive_document_never_steal_focus() {
        for explicit in [false,true] {for orphaned in [false,true] {
            assert!(!should_restore(true,true,explicit,orphaned));
            assert!(!should_restore(false,false,explicit,orphaned));
            assert!(!should_restore(false,true,explicit,orphaned));
        }}
    }

    #[test]
    fn lost_modal_node_restores_but_live_input_keeps_focus() {
        assert!(should_restore(true,false,false,true));
        assert!(!should_restore(true,false,false,false));
    }

    #[test]
    fn dropdown_completion_restores_orphaned_focus_without_stealing_input_or_modal_focus() {
        assert!(should_restore(true,false,false,true));
        assert!(!should_restore(true,false,false,false));
        assert!(!should_restore(true,true,false,true));
    }
}
