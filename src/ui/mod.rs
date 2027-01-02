pub mod app_layout;
pub mod apply_review;
pub mod comment_navigator;
pub mod comment_panel;
pub mod commit_row;
pub mod diff_side_by_side;
pub mod diff_unified;
pub mod diff_view;
pub mod file_list;
pub mod file_picker;
pub mod help_popup;
pub mod inline_commit_selector;
mod line_window;
pub mod pr_info_panel;
pub mod row_height;
pub mod selector;
pub mod status_bar;
pub mod styles;
pub mod submit_modals;
pub mod summary_popup;
pub mod text_utils;
pub mod theme_picker;

pub use app_layout::render;

#[cfg(test)]
mod remote_thread_parity_tests;
