pub mod app;
pub mod cli;
pub mod comment_vim;
pub mod config;
pub mod editor;
pub(crate) mod emoji;
pub mod error;
pub mod forge;
pub mod handler;
pub mod hash;
pub mod input;
pub mod model;
pub mod output;
pub mod persistence;
pub mod process;
pub mod profile;
pub mod resume;
pub mod review_cli;
pub mod review_store;
pub mod slug;
pub mod syntax;
pub mod terminal_state;
pub mod text_edit;
pub mod theme;
pub mod tuicrignore;
pub mod ui;
pub mod update;
pub mod vcs;
pub(crate) mod word_diff;

pub use error::{Result, TuicrError};
// Routed through the `vcs` facade; keeps `tuicr::generated::detect_generated` stable.
pub use model::{Comment, CommentType, LineRange, LineSide, ReviewSession, SessionDiffSource};
pub use review_store::{
    AddCommentRequest, CommentTarget, ReviewStore, SessionRef, SessionSummary,
    add_comment_to_session,
};
pub use vcs::generated;

/// Expands a leading `~/` against the user's home directory.
///
/// Extra slashes after `~/` are trimmed, and rooted suffixes (such as a
/// Windows drive prefix like `~/C:\...`) are left unexpanded so `Path::join`
/// never discards the home directory.
pub(crate) fn expand_tilde(path: &str) -> std::path::PathBuf {
    if !path.starts_with("~/") {
        return std::path::PathBuf::from(path);
    }
    let home = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
    expand_tilde_with(path, home.as_deref())
}

fn expand_tilde_with(path: &str, home: Option<&std::path::Path>) -> std::path::PathBuf {
    use std::path::{Component, Path, PathBuf};

    let Some(rest) = path.strip_prefix("~/").map(|s| s.trim_start_matches('/')) else {
        return PathBuf::from(path);
    };
    if matches!(
        Path::new(rest).components().next(),
        Some(Component::Prefix(_) | Component::RootDir)
    ) {
        return PathBuf::from(path);
    }
    match home {
        Some(home) => home.join(rest),
        None => PathBuf::from(path),
    }
}

/// Serializes test-only process environment mutations across modules.
#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Compiles the examples in `docs/LIBRARY.md` as doctests so the published
/// library guide cannot drift from the API.
#[cfg(doctest)]
#[doc = include_str!("../docs/LIBRARY.md")]
pub struct LibraryGuideDoctests;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::expand_tilde_with;

    #[cfg(unix)]
    #[test]
    fn expand_tilde_joins_home_and_trims_repeated_slashes() {
        let home = Path::new("/home/alice");
        assert_eq!(
            expand_tilde_with("~/.local/lib/tuicr-editor/nvim", Some(home)),
            Path::new("/home/alice/.local/lib/tuicr-editor/nvim")
        );
        assert_eq!(
            expand_tilde_with("~//bin/nvim", Some(home)),
            Path::new("/home/alice/bin/nvim")
        );
    }

    #[test]
    fn expand_tilde_leaves_missing_home_and_non_home_prefixes_unchanged() {
        assert_eq!(expand_tilde_with("~/bin/ed", None), Path::new("~/bin/ed"));
        assert_eq!(
            expand_tilde_with("~other/bin/ed", Some(Path::new("/home/alice"))),
            Path::new("~other/bin/ed")
        );
    }

    #[cfg(windows)]
    #[test]
    fn expand_tilde_does_not_discard_home_on_drive_prefix() {
        assert_eq!(
            expand_tilde_with(r"~/C:\Windows\cmd.exe", Some(Path::new(r"C:\Users\alice"))),
            Path::new(r"~/C:\Windows\cmd.exe")
        );
    }
}
