//! PureOffice's document engine, free of any UI: the block model, DocxXML
//! reading and writing, the editing core with undo, the library on disk,
//! and Markdown / HTML import plus Markdown export.

pub mod docx;
pub mod docxml;
pub mod editor;
pub mod emoji;
pub mod lang;
pub mod markdown;
pub mod model;
pub mod page;
pub mod palette;
pub mod pdf;
pub mod paste;
pub mod print;
pub mod store;
pub mod time;
