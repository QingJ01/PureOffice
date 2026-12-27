//! pureoffice: a number that says which content a chunk of rows has.

use std::sync::atomic::{AtomicU64, Ordering};

static LAST: AtomicU64 = AtomicU64::new(0);

/// A number nothing else in this process has been given.
pub(crate) fn unique() -> u64 {
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Two chunks with the same stamp have the same content. A write forgets the
/// stamp; the next one to ask gives the content a new one. A copy keeps it.
#[derive(Default, Debug)]
pub(crate) struct Stamp(AtomicU64);

impl Stamp {
    #[inline]
    pub(super) fn forget(&mut self) {
        *self.0.get_mut() = 0;
    }

    pub(super) fn get(&self) -> u64 {
        match self.0.load(Ordering::Relaxed) {
            0 => {
                let stamp = unique();
                // Someone else asking at the same time may have been first.
                match self.0.compare_exchange(0, stamp, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => stamp,
                    Err(other) => other,
                }
            }
            stamp => stamp,
        }
    }

    pub(super) fn set(&mut self, stamp: u64) {
        *self.0.get_mut() = stamp;
    }
}

impl Clone for Stamp {
    fn clone(&self) -> Self {
        Stamp(AtomicU64::new(self.0.load(Ordering::Relaxed)))
    }
}
