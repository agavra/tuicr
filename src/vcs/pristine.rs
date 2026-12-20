//! Compatibility path for the Git `--all-files` helpers.
//!
//! Core reaches `--all-files` through [`crate::vcs::detect_tracked_paths_vcs`],
//! [`VcsBackend::list_tracked_paths`](crate::vcs::VcsBackend::list_tracked_paths)
//! and [`VcsBackend::short_head_id`](crate::vcs::VcsBackend::short_head_id).
//! These re-exports keep library callers of `tuicr::vcs::pristine` compiling.

pub use super::git::tracked::{collect_tracked_paths, head_short_sha};
