//! Parts of a presentation that its copies share until one is changed.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// Used like the `T` in it. A copy costs nothing; the first change to a `T`
/// that something else still holds (the undo history, a file being written)
/// copies that one `T`. So write to it only when there is something to
/// change: `if s.dirty { s.dirty = false; }`, not `s.dirty = false`.
#[derive(Default, PartialEq)]
pub struct Shared<T>(Arc<T>);

impl<T> Shared<T> {
    pub fn same(a: &Self, b: &Self) -> bool { Arc::ptr_eq(&a.0, &b.0) }
}

impl<T: Clone> Shared<T> {
    pub fn into_inner(self) -> T { Arc::unwrap_or_clone(self.0) }
}

impl<T> Clone for Shared<T> { fn clone(&self) -> Self { Shared(self.0.clone()) } }
impl<T> From<T> for Shared<T> { fn from(t: T) -> Self { Shared(Arc::new(t)) } }
impl<T> Deref for Shared<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
impl<T: Clone> DerefMut for Shared<T> { fn deref_mut(&mut self) -> &mut T { Arc::make_mut(&mut self.0) } }
impl<T: std::fmt::Debug> std::fmt::Debug for Shared<T> { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { self.0.fmt(f) } }
