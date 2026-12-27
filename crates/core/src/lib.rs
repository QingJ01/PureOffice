//! PureOffice's document engine, free of any UI: the block model, DocxXML
//! reading and writing, the editing core with undo, the library on disk,
//! and Markdown / HTML import plus Markdown export.

pub mod doc;
pub(crate) mod column_revision;
mod doc_comments;
pub mod changes;
pub mod compatibility;
pub mod doc_write;
pub mod docx;
pub mod docxml;
pub mod editor;
pub mod emoji;
pub mod lang;
pub mod legacy;
pub mod markdown;
pub mod model;
pub(crate) mod move_revision;
pub mod odt;
pub mod page;
pub mod palette;
pub mod pdf;
pub mod pdf_portable;
pub mod paste;
pub mod print;
pub mod recovery;
pub mod rtf;
pub mod store;
pub mod table_style;
pub mod mail_merge;
pub mod clip;
pub mod compare;
pub mod index;
pub mod toc;
pub mod autocorrect;
pub mod time;
pub mod watermark;
pub mod wordart;
