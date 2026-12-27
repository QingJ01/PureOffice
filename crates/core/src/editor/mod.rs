//! The editing core: every structural change to a document goes through
//! [`core::Core`].

pub mod core;
pub mod case;
mod clip;
mod column_ops;
mod erase;
pub mod styles;
pub mod fields;
pub mod outline;
pub mod revise;
#[cfg(test)]
mod fuzz_tests;
pub mod table_ops;
