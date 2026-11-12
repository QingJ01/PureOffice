use gpui::*;
use pureoffice_opc::compatibility::Report;
use std::path::{Path,PathBuf};

pub trait CompatibleSave: Sized+'static {
    fn save_report(&self,path:&Path) -> Report;
    fn save_pending(&self) -> bool;
    fn set_save_pending(&mut self,pending:bool);
    fn write_approved(&mut self,path:PathBuf,cx:&mut Context<Self>);
}

pub fn request<V:CompatibleSave>(view:&mut V,path:PathBuf,window:&mut Window,cx:&mut Context<V>) {
    if view.save_pending() {return;}
    let report=view.save_report(&path);
    if report.is_empty() {view.write_approved(path,cx);return;}
    let english=crate::settings::english();
    let details=report.issues.iter().map(|i|format!("• {}",if english {&i.en} else {&i.zh})).collect::<Vec<_>>().join("\n");
    let detail=format!("{}: {}\n\n{}\n\n{}",crate::settings::tr("目标","Destination"),path.display(),details,
        crate::settings::tr("继续保存可能永久丢失信息。建议取消后另存为保留完整内容的格式。这不是完整的外部兼容性保证。","Continuing may permanently lose information. Cancel and save in a format that preserves the content. This is not a guarantee of full external compatibility."));
    let mut buttons=vec![PromptButton::cancel(crate::settings::tr("取消","Cancel"))];
    if !report.blocked() {buttons.push(PromptButton::new(crate::settings::tr("仍然保存","Save anyway")));}
    view.set_save_pending(true);
    let title=if report.blocked() {crate::settings::tr("无法安全保存","Cannot save safely")} else {crate::settings::tr("保存前兼容性检查","Compatibility check before saving")};
    let rx=window.prompt(PromptLevel::Warning,title,Some(&detail),&buttons,cx);
    cx.notify();
    cx.spawn_in(window,async move |this,cx| {
        let approved=rx.await.ok()==Some(1)&&!report.blocked();
        let _=this.update_in(cx,|v,w,cx| {
            v.set_save_pending(false);
            if approved {
                // A queued edit must not reuse approval for a different set of losses.
                if v.save_report(&path)!=report {request(v,path,w,cx);}
                else {v.write_approved(path,cx);}
            }
            crate::office::restore_editor_focus(w,cx.entity_id(),cx);
            cx.notify();
        });
    }).detach();
}
