//! macOS's spelling service (NSSpellChecker) as the speller's backend: its
//! English dictionaries know names and new words the built-in list does
//! not. Asked only on the main thread (AppKit); elsewhere, or when the
//! service is missing, it gives no answer and the built-in list decides.
//! Words are never taught to it (`learnWord:` would change every app's
//! dictionary); 添加到词典 goes to our own user dictionary.

use objc::rc::autoreleasepool;
use objc::runtime::{BOOL, NO, Object};
use objc::{class, msg_send, sel, sel_impl};
use std::ffi::CStr;
use std::os::raw::c_char;
use std::sync::OnceLock;

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRange { location: usize, length: usize }

const NOT_FOUND: usize = isize::MAX as usize;

/// Set up on the first question asked on the main thread.
#[derive(Default)]
pub struct System { state: OnceLock<Option<State>> }

struct State {
    /// Our own spell document: whatever the service remembers per document stays ours.
    tag: isize,
    /// English dictionaries installed, US first: a word right in any is right.
    languages: Vec<String>,
}

impl System {
    /// None off the main thread, and when the service has no English.
    fn state(&self) -> Option<&State> {
        if !main_thread() { return None }
        self.state.get_or_init(|| autoreleasepool(|| unsafe {
            let checker = checker()?;
            let tag: isize = msg_send![class!(NSSpellChecker), uniqueSpellDocumentTag];
            let list: *mut Object = msg_send![checker, availableLanguages];
            let mut have = vec![];
            if !list.is_null() {
                let n: usize = msg_send![list, count];
                for i in 0..n { let s: *mut Object = msg_send![list, objectAtIndex: i]; if let Some(s) = string(s) { have.push(s) } }
            }
            let has = |l: &str| have.iter().any(|h| h == l);
            let primary = ["en", "en_US"].into_iter().find(|l| has(l));
            let languages: Vec<String> = primary.into_iter().chain(has("en_GB").then_some("en_GB")).map(String::from).collect();
            (!languages.is_empty()).then_some(State { tag, languages })
        })).as_ref()
    }
}

impl pureoffice_spell::Backend for System {
    fn check(&self, word: &str) -> Option<bool> {
        let st = self.state()?;
        autoreleasepool(|| unsafe {
            let checker = checker()?;
            let s = Ns::new(word)?;
            for lang in &st.languages {
                let l = Ns::new(lang)?;
                let r: NSRange = msg_send![checker, checkSpellingOfString: s.0 startingAt: 0isize language: l.0 wrap: NO inSpellDocumentWithTag: st.tag wordCount: std::ptr::null_mut::<isize>()];
                if r.location == NOT_FOUND || r.length == 0 { return Some(true) }
            }
            Some(false)
        })
    }

    fn suggest(&self, word: &str) -> Option<Vec<String>> {
        let st = self.state()?;
        autoreleasepool(|| unsafe {
            let checker = checker()?;
            let s = Ns::new(word)?;
            let l = Ns::new(&st.languages[0])?;
            let len: usize = msg_send![s.0, length];
            let list: *mut Object = msg_send![checker, guessesForWordRange: NSRange { location: 0, length: len } inString: s.0 language: l.0 inSpellDocumentWithTag: st.tag];
            if list.is_null() { return None }
            let n: usize = msg_send![list, count];
            let mut out = vec![];
            for i in 0..n { let g: *mut Object = msg_send![list, objectAtIndex: i]; if let Some(g) = string(g) { out.push(g) } }
            Some(out)
        })
    }
}

fn main_thread() -> bool {
    let main: BOOL = unsafe { msg_send![class!(NSThread), isMainThread] };
    main != NO
}

unsafe fn checker() -> Option<*mut Object> {
    let c: *mut Object = unsafe { msg_send![class!(NSSpellChecker), sharedSpellChecker] };
    (!c.is_null()).then_some(c)
}

/// An owned NSString, released when dropped.
struct Ns(*mut Object);

impl Ns {
    unsafe fn new(s: &str) -> Option<Ns> {
        let o: *mut Object = unsafe { msg_send![class!(NSString), alloc] };
        let o: *mut Object = unsafe { msg_send![o, initWithBytes: s.as_ptr() length: s.len() encoding: 4usize] }; // NSUTF8StringEncoding
        (!o.is_null()).then_some(Ns(o))
    }
}

impl Drop for Ns {
    fn drop(&mut self) { let _: () = unsafe { msg_send![self.0, release] }; }
}

unsafe fn string(s: *mut Object) -> Option<String> {
    if s.is_null() { return None }
    let p: *const c_char = unsafe { msg_send![s, UTF8String] };
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use pureoffice_spell::Backend;

    /// Test threads are not the main thread: the service stays out of the
    /// way and the built-in list answers.
    #[test]
    fn off_the_main_thread_it_does_not_answer() {
        // One test thread runs tests on the main thread: nothing to show then.
        if super::main_thread() { return }
        let s = super::System::default();
        assert_eq!(s.check("teh"), None);
        assert_eq!(s.suggest("teh"), None);
        assert!(s.state.get().is_none(), "not set up off the main thread");
    }
}
