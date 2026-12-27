//! 保存 in the background. The main thread only copies the document; a thread
//! checks the file on disk, builds the new one and writes it. The view counts
//! as saved when that is done, without what was edited in the meantime.
use crate::compatibility::{self,CompatibleSave};
use crate::crypt::{self,FileIdentity,ProtectionState};
use crate::office::DocViewEvent;
use crate::save_conflict::{FileFingerprint,SaveTarget};
use gpui::*;
use pureoffice_opc::{FileKind,compatibility::Report};
use std::cell::RefCell;
use std::path::{Path,PathBuf};
use std::sync::{Condvar,Mutex,MutexGuard,PoisonError};

/// Documents are walked recursively, for which the main thread has 8 MB of
/// stack; a thread of the background pool has 512 KB on macOS.
const STACK:usize=16<<20;

/// Run `f` on a thread of its own and wait for it, from a background task.
/// `None`: it panicked.
pub(crate) fn aside<T:Send+'static>(name:&str,f:impl FnOnce()->T+Send+'static)->Option<T> {
    std::thread::Builder::new().name(name.into()).stack_size(STACK).spawn(f).ok()?.join().ok()
}

/// What waits for a save: called with whether it worked.
pub type Then=Box<dyn FnOnce(bool,&mut App)>;

/// A view's side of saving.
#[derive(Default)]
pub struct Saver {
    /// A question about the save is open.
    pub(crate) pending:bool,
    /// The file as it was opened or last saved.
    pub(crate) fingerprint:Option<FileFingerprint>,
    /// From the copy until the file is written, or the save was given up.
    running:bool,
    /// The edits up to the last copy are not in a file (yet).
    unsaved:bool,
    /// Asked for while running: the same file once more (`None`), or 另存为.
    next:Vec<Option<PathBuf>>,
    waiting:RefCell<Vec<Then>>,
}

impl Saver {
    pub(crate) fn opened(fingerprint:Option<FileFingerprint>)->Self {Self {fingerprint,..Self::default()}}
    pub(crate) fn running(&self)->bool {self.running}
    pub(crate) fn unsaved(&self)->bool {self.unsaved}
    /// The document is back at what the file holds.
    pub(crate) fn unchanged(&mut self) {if !self.running {self.unsaved=false;}}

    /// ⌘S: `true` when a copy is being written, after which it saves again.
    pub(crate) fn again(&mut self)->bool {
        if self.running&&!self.next.contains(&None) {self.next.push(None);}
        self.running
    }

    /// Given up, to start over with another question.
    pub(crate) fn stopped(&mut self) {self.running=false;}
    pub(crate) fn queue(&mut self,path:PathBuf) {self.next.push(Some(path));}

    /// `then` runs when nothing is being written any more, outside any window
    /// update. `false`: nothing is now, and it is dropped.
    pub(crate) fn when_done(&self,then:Then)->bool {
        if self.running {self.waiting.borrow_mut().push(then);}
        self.running
    }
}

/// The file's bytes, and what the view needs to know about them.
type Built<T>=Result<(Vec<u8>,T),String>;

/// A copy of the document, and how to make the file of it.
pub(crate) struct Job<T> {
    pub kind:FileKind,
    /// For a component that can have an open password.
    pub protection:Option<ProtectionState>,
    pub build:Box<dyn FnOnce()->Built<T>+Send>,
}

enum Outcome<T> {
    /// The file is not the one that was opened; nothing was written.
    Conflict(SaveTarget),
    Written {fingerprint:Option<FileFingerprint>,identity:std::io::Result<FileIdentity>,encrypted:bool,extra:T},
}

fn lock<T>(m:&Mutex<T>)->MutexGuard<'_,T> {m.lock().unwrap_or_else(PoisonError::into_inner)}

/// Held from the last look at the file to its replacement, so two tabs cannot
/// both find it unchanged.
static REPLACING:Mutex<()>=Mutex::new(());

static RUNNING:Mutex<usize>=Mutex::new(0);
static STOPPED:Condvar=Condvar::new();

/// One save on its way to the disk.
struct Running;

impl Running {fn new()->Self {*lock(&RUNNING)+=1;Self}}

impl Drop for Running {
    fn drop(&mut self) {*lock(&RUNNING)-=1;STOPPED.notify_all();}
}

/// Last resort (the system logging out): the app ends once every save that
/// was started is written. ⌘Q and closing a window wait without blocking.
pub(crate) fn finish_all() {
    drop(STOPPED.wait_while(lock(&RUNNING),|n|*n>0));
}

fn write<T>(job:Job<T>,path:&Path,current:Option<PathBuf>,baseline:Option<FileFingerprint>,approved:Option<SaveTarget>)->Result<Outcome<T>,String> {
    let (conflict,target)=SaveTarget::check(current.as_deref(),baseline,path);
    if conflict&&approved!=Some(target) {return Ok(Outcome::Conflict(target));}
    let (bytes,extra)=(job.build)()?;
    let password=job.protection.as_ref().and_then(|p|p.output_password(job.kind));
    let bytes=crypt::seal(bytes,password);
    if let Some(p)=&job.protection {p.authorize_save(path,job.kind)?;}
    let one=lock(&REPLACING);
    let fingerprint=target.write(path,&bytes).map_err(|e|e.to_string())?;
    let identity=ProtectionState::identify(path);
    drop(one);
    Ok(Outcome::Written {fingerprint,identity,encrypted:password.is_some(),extra})
}

/// Save to `path`. `approved`: the changed file on disk that may be replaced.
pub(crate) fn start<V:CompatibleSave>(view:&mut V,path:PathBuf,report:Report,approved:Option<SaveTarget>,window:&mut Window,cx:&mut Context<V>) {
    let Some(job)=view.copy_to_save(&path,cx) else {settle(view,false,window,cx);return;};
    let (unsaved,current)=(view.dirty(cx),view.path());
    // From here on the flag means: edited since the copy.
    *view.edited()=false;
    let saver=view.saver_mut();
    saver.running=true;saver.unsaved=unsaved;
    let (baseline,to,running)=(saver.fingerprint,path.clone(),Running::new());
    let written=cx.background_executor().spawn(async move {
        let _running=running;
        aside("save",move||write(job,&to,current,baseline,approved))
            .unwrap_or_else(||Err(crate::settings::tr("无法生成文件","The file could not be built").into()))
    });
    cx.notify();
    cx.spawn_in(window,async move |this,cx| {
        let outcome=written.await;
        let _=this.update_in(cx,|v,window,cx|finish(v,path,report,outcome,window,cx));
    }).detach();
}

fn finish<V:CompatibleSave>(view:&mut V,path:PathBuf,report:Report,outcome:Result<Outcome<V::Extra>,String>,window:&mut Window,cx:&mut Context<V>) {
    let written=match outcome {
        Ok(Outcome::Conflict(target))=>{compatibility::ask_overwrite(view,path,report,target,window,cx);return;}
        Ok(Outcome::Written {fingerprint,identity,encrypted,extra})=>
            view.protection().map_or(Ok(()),|p|p.saved(identity,encrypted)).map(|()|(fingerprint,extra)),
        Err(e)=>Err(e),
    };
    let saved=written.is_ok();
    match written {
        Ok((fingerprint,extra))=>{
            let saver=view.saver_mut();
            saver.fingerprint=fingerprint;saver.unsaved=false;
            view.save_done(path,extra,cx);
            cx.emit(DocViewEvent::Saved);
        }
        Err(e)=>view.save_failed(&e,cx),
    }
    settle(view,saved,window,cx);
}

/// The save is over, or was given up: go on with what was asked for meanwhile.
pub(crate) fn settle<V:CompatibleSave>(view:&mut V,saved:bool,window:&mut Window,cx:&mut Context<V>) {
    view.saver_mut().running=false;
    loop {
        let saver=view.saver_mut();
        if saver.running||saver.pending||saver.next.is_empty() {break;}
        let path=match saver.next.remove(0) {
            None if saved&&*view.edited()=>view.path(),
            // Nothing new since, or the message about the failure stands.
            None=>None,
            path=>path,
        };
        if let Some(path)=path {compatibility::request(view,path,window,cx);}
    }
    let saver=view.saver_mut();
    if !saver.running&&!saver.pending {
        let waiting=saver.waiting.take();
        cx.defer(move |cx|for then in waiting {then(saved,cx);});
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::{Arc,Barrier,atomic::{AtomicBool,Ordering}},time::Duration};

    fn job(text:&'static str)->Job<()> {
        Job {kind:FileKind::Txt,protection:None,build:Box::new(move ||Ok((text.as_bytes().to_vec(),())))}
    }

    /// Two tabs with the same file, saved together: one is written, the other
    /// finds the file changed.
    #[::core::prelude::v1::test]
    fn one_of_two_saves_to_a_file_wins() {
        let path=std::env::temp_dir().join(format!("pureoffice-saving-{}",uuid::Uuid::new_v4()));
        for _ in 0..60 {
            std::fs::write(&path,b"opened").unwrap();
            let (_,opened)=crate::save_conflict::read_file(&path).unwrap();
            let together=Arc::new(Barrier::new(2));
            let written=["one","two"].map(|text| {
                let (path,together)=(path.clone(),together.clone());
                std::thread::spawn(move || {
                    together.wait();
                    matches!(write(job(text),&path,Some(path.clone()),Some(opened),None),Ok(Outcome::Written {..})).then_some(text)
                })
            }).map(|t|t.join().unwrap());
            let winner=written.iter().flatten().copied().collect::<Vec<_>>();
            assert_eq!(winner.len(),1,"{written:?}");
            assert_eq!(std::fs::read(&path).unwrap(),winner[0].as_bytes());
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[::core::prelude::v1::test]
    fn the_app_ends_after_the_file_is_written() {
        let done=Arc::new(AtomicBool::new(false));
        let (running,set)=(Running::new(),done.clone());
        let save=std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            set.store(true,Ordering::SeqCst);
            drop(running);
        });
        finish_all();
        assert!(done.load(Ordering::SeqCst));
        save.join().unwrap();
    }

    #[::core::prelude::v1::test]
    fn a_crash_while_building_is_an_error() {
        assert_eq!(aside("save",||1),Some(1));
        assert_eq!(aside::<i32>("save",||panic!("synthetic")),None);
    }
}
