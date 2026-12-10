pub mod markdown;

pub use markdown::{
    ExportDiff, copy_text_to_clipboard, export_to_clipboard, export_to_file,
    generate_export_content,
};
pub(crate) use markdown::{
    copy_text_to_clipboard_with, export_to_clipboard_with, has_exportable_comments,
    has_exported_local_comments,
};
