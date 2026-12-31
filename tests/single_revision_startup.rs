use std::{fs, path::Path};

use git2::{Repository, Signature};
use tuicr::{
    app::{App, AppStartupOptions, CommitSelectionStart},
    theme::Theme,
    vcs::{DiffWhitespaceMode, git::GitBackendPreference},
};

fn commit_file(repo: &Repository, content: &str, message: &str) {
    fs::write(repo.workdir().unwrap().join("fixture.txt"), content).unwrap();

    let mut index = repo.index().unwrap();
    index.add_path(Path::new("fixture.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = Signature::now("tuicr test", "tuicr-test@example.invalid").unwrap();
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents = parent.iter().collect::<Vec<_>>();

    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parents,
    )
    .unwrap();
}

#[test]
fn should_select_the_only_commit_when_started_with_one_revision() {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    commit_file(&repo, "first\n", "first commit");
    commit_file(&repo, "second\n", "second commit");
    drop(repo);

    // App::new discovers the repository from the process cwd and writes its
    // session under the user's data dir (HOME on macOS, XDG_DATA_HOME on
    // Linux). This is the only test in its own process, so redirecting them
    // cannot race anything else.
    let home = tempfile::tempdir().unwrap();
    let original_dir = std::env::current_dir().unwrap();
    std::env::set_current_dir(temp.path()).unwrap();
    // SAFETY: single-threaded test process; nothing else reads the environment.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("XDG_DATA_HOME", home.path().join("data"));
    }

    let app = App::new(
        Theme::dark(),
        None,
        false,
        AppStartupOptions {
            revisions: Some("HEAD~1..HEAD"),
            working_tree: false,
            path_filter: None,
            file_path: None,
            all_files: false,
            forge_backend_options: tuicr::app::ForgeBackendOptions {
                show_pr_comments: false,
                ..tuicr::app::ForgeBackendOptions::default()
            },
            pr_comments_visibility: None,
            git_backend_preference: GitBackendPreference::Libgit2,
            diff_whitespace_mode: DiffWhitespaceMode::default(),
            include_untracked: true,
            staged_markers: false,
            commit_selection: CommitSelectionStart::All,
            pr_target: None,
            pr_current_branch: false,
            repo_url_override: None,
            stdin_diff: None,
        },
    )
    .unwrap();
    std::env::set_current_dir(original_dir).unwrap();
    // Windows resolves the data dir through a known folder that no environment
    // variable moves, so there is nothing to find here.
    assert!(
        cfg!(windows) || fs::read_dir(home.path()).unwrap().next().is_some(),
        "startup should have created its reviews dir under the temporary HOME"
    );

    // The selector path selects the lone commit, which is what stamps new
    // comments with its sha. The pane itself stays hidden.
    assert_eq!(app.review_commits.len(), 1);
    assert_eq!(app.commit_selection_range, Some((0, 0)));
    assert!(!app.show_commit_selector);
}
