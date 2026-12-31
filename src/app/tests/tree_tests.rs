use crate::app::*;
use crate::model::{DiffFile, DiffLine, FileStatus};
use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};

fn make_file(path: &str) -> DiffFile {
    DiffFile {
        is_unavailable: false,
        old_path: None,
        new_path: Some(PathBuf::from(path)),
        status: FileStatus::Modified,
        hunks: vec![],
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash: 0,
    }
}

// Reference implementation from before the ancestor walk.
fn collapsed_dirs_by_prefix(app: &App, new_files: &[DiffFile]) -> HashSet<String> {
    let old_files = app.range_diff_files.as_ref().unwrap_or(&app.diff_files);
    let subtree = |files: &[DiffFile], dir: &str| {
        files
            .iter()
            .filter(|f| !f.is_commit_message && f.display_path().starts_with(dir))
            .map(|f| {
                let state = (f.old_path.clone(), f.status, f.content_hash);
                (f.display_path().clone(), state)
            })
            .collect::<HashMap<_, _>>()
    };
    app.diff_files
        .iter()
        .flat_map(|f| f.display_path().ancestors().skip(1))
        .filter(|dir| *dir != Path::new(""))
        .map(|dir| dir.to_string_lossy().into_owned())
        .filter(|dir| !app.expanded_dirs.contains(dir))
        .filter(|dir| subtree(old_files, dir) == subtree(new_files, dir))
        .collect()
}

fn assert_unchanged_collapsed_dirs(app: &App, new_files: &[DiffFile], expected: &[&str]) {
    let actual: HashSet<_> = app
        .unchanged_collapsed_dirs(new_files)
        .into_iter()
        .collect();
    assert_eq!(actual, collapsed_dirs_by_prefix(app, new_files));
    assert_eq!(actual, expected.iter().map(|dir| dir.to_string()).collect());
}

#[test]
fn reload_keeps_collapsed_only_subtrees_with_unchanged_file_identities() {
    let mut app = app_with(&[
        "a/nested/keep.rs",
        "a/keep.rs",
        "ab/nested/modified.rs",
        "added/keep.rs",
        "removed/keep.rs",
        "removed/gone.rs",
        "vanished/only.rs",
        "from/renamed.rs",
        "to/keep.rs",
        "status/file.rs",
        "origin/file.rs",
        "open/file.rs",
    ]);
    app.collapse_all_dirs();
    app.toggle_directory("open");

    let mut renamed = make_file("to/renamed.rs");
    renamed.old_path = Some(PathBuf::from("from/renamed.rs"));
    renamed.status = FileStatus::Renamed;
    let new_files = [
        make_file("a/nested/keep.rs"),
        make_file("a/keep.rs"),
        DiffFile {
            content_hash: 1,
            ..make_file("ab/nested/modified.rs")
        },
        make_file("added/keep.rs"),
        make_file("added/new.rs"),
        make_file("removed/keep.rs"),
        make_file("to/keep.rs"),
        renamed,
        DiffFile {
            status: FileStatus::Added,
            ..make_file("status/file.rs")
        },
        DiffFile {
            old_path: Some(PathBuf::from("other/file.rs")),
            ..make_file("origin/file.rs")
        },
        make_file("open/file.rs"),
    ];
    assert_unchanged_collapsed_dirs(&app, &new_files, &["a", "a/nested"]);
    assert_unchanged_collapsed_dirs(&app, &[], &[]);
    app.diff_files.clear();
    assert_unchanged_collapsed_dirs(&app, &new_files, &[]);
    assert_unchanged_collapsed_dirs(&app, &[], &[]);
}

#[test]
fn reload_compares_last_duplicate_in_whole_pr_and_matches_paths_equal_to_the_dir() {
    let mut app = app_with(&[]);
    app.expanded_dirs.clear();
    app.diff_files = vec![
        DiffFile {
            content_hash: 1,
            ..make_file("duplicate/same.rs")
        },
        make_file("same/path/file.rs"),
        make_file("pseudo/message"),
    ];
    let duplicate = make_file("duplicate/same.rs");
    let alias = make_file("duplicate//./same.rs");
    let ignored = DiffFile {
        is_commit_message: true,
        ..make_file("pseudo/message")
    };
    app.range_diff_files = Some(vec![
        DiffFile {
            content_hash: 2,
            ..alias.clone()
        },
        duplicate.clone(),
        make_file("same/path/file.rs"),
        ignored,
    ]);
    let mut new_files = vec![
        DiffFile {
            content_hash: 3,
            ..alias
        },
        duplicate,
        make_file("same/path/file.rs"),
        make_file("same/path"),
        DiffFile {
            is_commit_message: true,
            content_hash: 4,
            ..make_file("pseudo/message")
        },
    ];
    assert_unchanged_collapsed_dirs(&app, &new_files, &["duplicate", "pseudo"]);
    new_files.swap(0, 1);
    assert_unchanged_collapsed_dirs(&app, &new_files, &["pseudo"]);
}

#[cfg(unix)]
#[test]
fn reload_matches_lossy_tree_labels_against_exact_file_paths() {
    use std::os::unix::ffi::OsStrExt;

    let mut app = app_with(&["valid/main.rs"]);
    app.collapse_all_dirs();
    let path = |bytes| Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf();
    let invalid_file = DiffFile {
        new_path: Some(path(b"valid/\xff/nested/\xfe.rs")),
        ..make_file("unused")
    };
    app.diff_files.push(invalid_file);
    let mut new_files = app.diff_files.clone();
    new_files[1].new_path = Some(path(b"valid/\xff/nested/\xfd.rs"));
    assert_unchanged_collapsed_dirs(&app, &new_files, &["valid/�", "valid/�/nested"]);

    new_files.push(make_file("valid/�/nested/new.rs"));
    assert_unchanged_collapsed_dirs(&app, &new_files, &[]);
}

fn visible_file_count(app: &App) -> usize {
    app.build_visible_items()
        .iter()
        .filter(|i| matches!(i, FileTreeItem::File { .. }))
        .count()
}

fn visible_dir_count(app: &App) -> usize {
    app.build_visible_items()
        .iter()
        .filter(|i| matches!(i, FileTreeItem::Directory { .. }))
        .count()
}

#[test]
fn cursor_sync_selects_the_file_tree_row_including_directory_rows() {
    let mut app = app_with(&["README.md", "src/app.rs"]);
    app.expand_all_dirs();
    app.jump_to_file(1);
    assert_eq!(app.file_list_state.selected(), 2);

    app.file_list_state.select(0);
    app.update_current_file_from_cursor();

    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(app.file_list_state.selected(), 2);
    assert!(matches!(
        app.get_selected_tree_item(),
        Some(FileTreeItem::File { file_idx: 1, .. })
    ));
}

#[test]
fn cursor_sync_selects_collapsed_ancestor_for_a_hidden_file() {
    let mut app = app_with(&["README.md", "src/app.rs"]);
    app.expand_all_dirs();
    app.jump_to_file(1);
    app.collapse_all_dirs();
    app.file_list_state.select(0);

    app.update_current_file_from_cursor();

    assert_eq!(app.file_list_state.selected(), 1);
    assert!(matches!(
        app.get_selected_tree_item(),
        Some(FileTreeItem::Directory { path, .. }) if path == "src"
    ));
}

#[test]
fn test_expand_all_shows_all_files() {
    let mut app = app_with(&["src/ui/app.rs", "src/ui/help.rs", "src/main.rs"]);
    app.collapse_all_dirs();
    assert_eq!(visible_file_count(&app), 0);

    app.expand_all_dirs();
    assert_eq!(visible_file_count(&app), 3);
}

#[test]
fn test_collapse_all_hides_all_files() {
    let mut app = app_with(&["src/ui/app.rs", "src/main.rs"]);
    app.expand_all_dirs();
    app.collapse_all_dirs();

    assert_eq!(visible_file_count(&app), 0);
    assert_eq!(visible_dir_count(&app), 1); // only "src" visible
}

#[test]
fn test_collapse_parent_hides_nested_dirs() {
    let mut app = app_with(&["src/ui/components/button.rs"]);
    app.expand_all_dirs();
    assert_eq!(visible_dir_count(&app), 3); // src, src/ui, src/ui/components

    app.toggle_directory("src");
    let items = app.build_visible_items();
    assert_eq!(items.len(), 1); // only collapsed "src" dir
    assert!(matches!(
        &items[0],
        FileTreeItem::Directory {
            expanded: false,
            ..
        }
    ));
}

#[test]
fn test_root_files_always_visible() {
    let mut app = app_with(&["README.md", "Cargo.toml"]);
    app.collapse_all_dirs();

    assert_eq!(visible_file_count(&app), 2);
}

#[test]
fn test_tree_depth_correct() {
    let mut app = app_with(&["a/b/c/file.rs"]);
    app.expand_all_dirs();

    let items = app.build_visible_items();
    assert!(matches!(&items[0], FileTreeItem::Directory { depth: 0, path, .. } if path == "a"));
    assert!(matches!(&items[1], FileTreeItem::Directory { depth: 1, path, .. } if path == "a/b"));
    assert!(matches!(&items[2], FileTreeItem::Directory { depth: 2, path, .. } if path == "a/b/c"));
    assert!(matches!(&items[3], FileTreeItem::File { depth: 3, .. }));
}

#[test]
fn test_toggle_expands_collapsed_dir() {
    let mut app = app_with(&["src/main.rs"]);
    app.collapse_all_dirs();
    assert_eq!(visible_file_count(&app), 0);

    app.toggle_directory("src");
    assert_eq!(visible_file_count(&app), 1);
}

#[test]
fn test_sibling_dirs_independent() {
    let mut app = app_with(&["src/app.rs", "tests/test.rs"]);
    app.expand_all_dirs();
    app.toggle_directory("src"); // collapse src

    assert_eq!(visible_file_count(&app), 1); // only tests/test.rs
}

struct StubVcs(VcsInfo);
impl VcsBackend for StubVcs {
    fn info(&self) -> &VcsInfo {
        &self.0
    }
    fn get_working_tree_diff(
        &self,
        _hl: &crate::syntax::SyntaxHighlighter,
    ) -> crate::error::Result<Vec<DiffFile>> {
        Ok(Vec::new())
    }
    fn fetch_context_lines(
        &self,
        _path: &std::path::Path,
        _status: FileStatus,
        _ref_commit: Option<&str>,
        _start: u32,
        _end: u32,
    ) -> crate::error::Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }
    fn file_line_count(
        &self,
        _path: &std::path::Path,
        _status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> crate::error::Result<u32> {
        Ok(0)
    }
}

fn app_with(paths: &[&str]) -> App {
    let vcs_info = VcsInfo {
        root_path: PathBuf::from("/tmp"),
        head_commit: "head".into(),
        branch_name: Some("main".into()),
        vcs_type: VcsType::Git,
    };
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );
    App::build(
        Box::new(StubVcs(vcs_info.clone())),
        vcs_info,
        crate::theme::Theme::dark(),
        None,
        false,
        paths.iter().map(|p| make_file(p)).collect(),
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app")
}

/// Renders the visible tree as (label, depth) pairs, with directories
/// suffixed by '/' so a mis-parented file is obvious in the assertion.
fn rendered_tree(app: &App) -> Vec<(String, usize)> {
    app.build_visible_items()
        .iter()
        .map(|item| match item {
            FileTreeItem::Directory { path, depth, .. } => (format!("{path}/"), *depth),
            FileTreeItem::File { file_idx, depth } => (
                app.diff_files[*file_idx]
                    .display_path()
                    .to_string_lossy()
                    .to_string(),
                *depth,
            ),
        })
        .collect()
}

#[test]
fn test_interleaved_paths_stay_under_own_directory() {
    // A sibling directory sharing a prefix used to sort between a directory
    // and its own subdirectory, because '.' sorts before '/'. That split the
    // ChronoStream subtree in two, and since build_visible_items emits a
    // directory header only once, ChronoStream/Subdir rendered indented under
    // ChronoStream.BuildTests.
    let mut app = app_with(&[
        "ChronoStream/Subdir/file.cs",
        "ChronoStream.BuildTests/test.cs",
        "ChronoStream/root.cs",
    ]);
    app.sort_files_by_directory(true);
    app.expand_all_dirs();

    assert_eq!(
        rendered_tree(&app),
        vec![
            ("ChronoStream/".to_string(), 0),
            ("ChronoStream/root.cs".to_string(), 1),
            ("ChronoStream/Subdir/".to_string(), 1),
            ("ChronoStream/Subdir/file.cs".to_string(), 2),
            ("ChronoStream.BuildTests/".to_string(), 0),
            ("ChronoStream.BuildTests/test.cs".to_string(), 1),
        ]
    );
}

#[test]
fn compact_folders_join_deep_chains_and_toggle_as_one_row() {
    let mut app = app_with(&["app/src/main/kotlin/Editor.kt"]);
    app.compact_folders = true;
    app.expand_all_dirs();
    assert_eq!(
        rendered_tree(&app),
        vec![
            ("app/src/main/kotlin/".into(), 0),
            ("app/src/main/kotlin/Editor.kt".into(), 1),
        ]
    );
    app.collapse_all_dirs();
    assert_eq!(app.build_visible_items().len(), 1);
    app.toggle_directory("app/src/main/kotlin");
    assert_eq!(app.build_visible_items().len(), 2);
    app.toggle_directory("app/src/main/kotlin");
    assert_eq!(app.build_visible_items().len(), 1);
    assert_eq!(app.file_list_state.selected(), 0);
}

#[test]
fn compact_folders_stop_at_files_and_branches() {
    let mut app = app_with(&[
        "README.md",
        "a/b/direct.kt",
        "a/b/c/d/one.kt",
        "a/b/e/two.kt",
    ]);
    app.compact_folders = true;
    assert_eq!(
        rendered_tree(&app),
        vec![
            ("README.md".into(), 0),
            ("a/b/".into(), 0),
            ("a/b/direct.kt".into(), 1),
            ("a/b/c/d/".into(), 1),
            ("a/b/c/d/one.kt".into(), 2),
            ("a/b/e/".into(), 1),
            ("a/b/e/two.kt".into(), 2),
        ]
    );
    app.collapse_all_dirs();
    assert_eq!(
        rendered_tree(&app),
        vec![("README.md".into(), 0), ("a/b/".into(), 0)]
    );
    app.expand_all_dirs();
    assert_eq!(app.build_visible_items().len(), 7);
}

#[test]
fn compact_folders_recompute_after_filter_and_search_reveals_full_path() {
    let mut app = app_with(&["a/b/c/one.kt", "a/b/d/two.kt"]);
    app.compact_folders = true;
    assert_eq!(app.build_visible_items().len(), 5);
    app.begin_file_tree_prompt(FileTreePrompt::Include);
    for ch in "one".chars() {
        app.file_tree_prompt_insert_char(ch);
    }
    app.commit_file_tree_prompt();
    assert_eq!(
        rendered_tree(&app),
        vec![("a/b/c/".into(), 0), ("a/b/c/one.kt".into(), 1)]
    );
    app.collapse_all_dirs();
    app.begin_file_tree_prompt(FileTreePrompt::Search);
    for ch in "a/b/c/one".chars() {
        app.file_tree_prompt_insert_char(ch);
    }
    app.commit_file_tree_prompt();
    assert!(matches!(
        app.get_selected_tree_item(),
        Some(FileTreeItem::File {
            file_idx: 0,
            depth: 1
        })
    ));
    app.clear_include_filter();
    assert_eq!(app.build_visible_items().len(), 4);
    app.expand_all_dirs();
    assert_eq!(app.build_visible_items().len(), 5);
}

#[test]
fn compact_folders_are_disabled_by_default() {
    let app = app_with(&["a/b/c/one.kt"]);
    assert!(!app.compact_folders);
    assert_eq!(app.build_visible_items().len(), 4);
}

#[test]
fn compact_folders_startup_keeps_selection_on_current_file() {
    let mut app = app_with(&["a/b/c/one.kt", "z/two.kt"]);
    let current_file_idx = app.diff_state.current_file_idx;
    app.set_compact_folders(true);
    assert!(
        matches!(app.get_selected_tree_item(), Some(FileTreeItem::File { file_idx, .. }) if file_idx == current_file_idx)
    );
}
