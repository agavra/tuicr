use git2::{Repository, RepositoryOpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Once;

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffLine, FileStatus};
use crate::syntax::SyntaxHighlighter;

use super::{context, diff, repository, staging};
use crate::vcs::traits::{
    ChangeKind, CommitInfo, DiffWhitespaceMode, ResolvedRevisionRange, VcsBackend, VcsInfo,
    VcsType, WorkingCopyModel,
};

/// Git backend implementation using the git2/libgit2 library.
pub struct Libgit2Backend {
    repo: Repository,
    info: VcsInfo,
    whitespace_mode: DiffWhitespaceMode,
    include_untracked: bool,
}

/// Declare libgit2 extensions tuicr understands so discovery doesn't refuse
/// repos that opt into newer git on-disk features.
///
/// Currently: `relativeworktrees` (git 2.48+ `worktree.useRelativePaths`).
/// Without this declaration libgit2 refuses to open a worktree created from a
/// bare clone with that setting — tuicr would surface as "Not a repository"
/// while plain `git status` works fine. Path resolution for relative
/// `gitdir:` pointers already works in libgit2; only the safety gate refuses.
fn register_supported_extensions() {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        // SAFETY: libgit2 stores extensions in a process-wide static. We call
        // this exactly once, before any repository is opened, via `Once`.
        unsafe {
            let _ = git2::opts::set_extensions(&["relativeworktrees"]);
        }
    });
}

impl Libgit2Backend {
    pub(super) fn config(&self) -> std::result::Result<git2::Config, git2::Error> {
        self.repo.config()
    }

    pub(super) fn discover_from(
        cwd: &Path,
        whitespace_mode: DiffWhitespaceMode,
        include_untracked: bool,
    ) -> Result<Self> {
        register_supported_extensions();
        // `Repository::discover` resolves the repository path first and then
        // reopens that path, which loses the worktree that `discover` found.
        // For `git init --separate-git-dir`, the Git directory lives outside
        // the worktree, so the reopen guesses the Git directory's parent as
        // the worktree. `open_ext` discovers and opens in one step, keeping
        // the worktree libgit2 resolved from the `.git` gitfile. `CROSS_FS`
        // keeps `discover`'s behavior of walking up past mount boundaries, so
        // a subdirectory on another filesystem still finds its repository.
        let repo = Repository::open_ext(
            cwd,
            RepositoryOpenFlags::CROSS_FS,
            std::iter::empty::<&std::ffi::OsStr>(),
        )
        .map_err(|_| TuicrError::NotARepository)?;

        let root_path = repo
            .workdir()
            .ok_or(TuicrError::NotARepository)?
            .to_path_buf();

        let head_commit = repo
            .head()
            .ok()
            .and_then(|h| h.peel_to_commit().ok())
            .map(|c| c.id().to_string())
            .unwrap_or_else(|| "HEAD".to_string());

        // For unborn HEAD (fresh `git init` / `git clone` of an empty remote),
        // `repo.head()` errors, so fall back to reading HEAD's symbolic target
        // directly. That way the status bar still shows e.g. `git:main` instead
        // of `git:detached` before the first commit lands.
        let branch_name = repo
            .head()
            .ok()
            .and_then(|h| {
                if h.is_branch() {
                    h.shorthand().ok().map(|s| s.to_string())
                } else {
                    None
                }
            })
            .or_else(|| {
                repo.find_reference("HEAD")
                    .ok()
                    .and_then(|r| r.symbolic_target().ok().flatten().map(str::to_string))
                    .and_then(|t| t.strip_prefix("refs/heads/").map(str::to_string))
            });

        let info = VcsInfo {
            root_path,
            head_commit,
            branch_name,
            vcs_type: VcsType::Git,
        };

        Ok(Self {
            repo,
            info,
            whitespace_mode,
            include_untracked,
        })
    }
}

impl VcsBackend for Libgit2Backend {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::StagingIndex
    }

    fn supports_revision_drafts(&self) -> bool {
        true
    }

    fn list_tracked_paths(&self, cwd: &Path) -> Result<Vec<PathBuf>> {
        super::tracked::collect_tracked_paths(cwd)
    }

    fn short_head_id(&self) -> String {
        super::tracked::head_short_sha(&self.info.root_path)
    }

    fn resolve_revision_draft_paths(&self, paths: &[String]) -> Result<Vec<PathBuf>> {
        super::drafts::resolve_paths(&self.info.root_path, paths)
    }

    fn load_revision_draft_diff(
        &self,
        paths: &[PathBuf],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        super::drafts::load_diff(&self.info.root_path, paths, highlighter)
    }

    fn supports_sparse_checkout(&self) -> bool {
        false
    }

    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        diff::get_working_tree_diff(
            &self.repo,
            &self.whitespace_mode,
            self.include_untracked,
            highlighter,
        )
    }

    fn get_staged_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        diff::get_staged_diff(&self.repo, &self.whitespace_mode, highlighter)
    }

    fn get_unstaged_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        diff::get_unstaged_diff(
            &self.repo,
            &self.whitespace_mode,
            self.include_untracked,
            highlighter,
        )
    }

    fn list_changed_paths(&self, kind: ChangeKind) -> Result<Vec<PathBuf>> {
        diff::list_changed_paths(&self.repo, kind, self.include_untracked)
    }

    fn fetch_context_lines(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
        start_line: u32,
        end_line: u32,
    ) -> Result<Vec<DiffLine>> {
        context::fetch_context_lines(
            &self.repo,
            file_path,
            file_status,
            ref_commit,
            start_line,
            end_line,
        )
    }

    fn file_line_count(
        &self,
        file_path: &Path,
        file_status: FileStatus,
        ref_commit: Option<&str>,
    ) -> Result<u32> {
        context::file_line_count(&self.repo, file_path, file_status, ref_commit)
    }

    fn get_recent_commits(&self, offset: usize, limit: usize) -> Result<Vec<CommitInfo>> {
        let git_commits = repository::get_recent_commits(&self.repo, offset, limit)?;
        Ok(git_commits
            .into_iter()
            .map(|c| CommitInfo {
                id: c.id,
                short_id: c.short_id,
                branch_name: c.branch_name,
                summary: c.summary,
                body: c.body,
                author: c.author,
                time: c.time,
            })
            .collect())
    }

    fn resolve_revision_range(&self, revisions: &str) -> Result<ResolvedRevisionRange<'static>> {
        repository::resolve_revision_range(&self.repo, revisions)
    }

    fn get_commit_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        diff::get_commit_range_diff(
            &self.repo,
            revision_range,
            &self.whitespace_mode,
            highlighter,
        )
    }

    fn get_commits_info(&self, ids: &[String]) -> Result<Vec<CommitInfo>> {
        let git_commits = repository::get_commits_info(&self.repo, ids)?;
        Ok(git_commits
            .into_iter()
            .map(|c| CommitInfo {
                id: c.id,
                short_id: c.short_id,
                branch_name: c.branch_name,
                summary: c.summary,
                body: c.body,
                author: c.author,
                time: c.time,
            })
            .collect())
    }

    fn get_working_tree_with_commits_diff(
        &self,
        commit_ids: &[String],
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        diff::get_working_tree_with_commits_diff(
            &self.repo,
            commit_ids,
            &self.whitespace_mode,
            self.include_untracked,
            highlighter,
        )
    }

    fn get_working_tree_with_range_diff(
        &self,
        revision_range: &ResolvedRevisionRange<'_>,
        highlighter: &SyntaxHighlighter,
    ) -> Result<Vec<DiffFile>> {
        diff::get_working_tree_with_range_diff(
            &self.repo,
            revision_range,
            &self.whitespace_mode,
            self.include_untracked,
            highlighter,
        )
    }

    fn stage_file(&self, path: &Path) -> Result<()> {
        staging::stage_file(&self.repo, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    fn git(workdir: &Path, args: &[&str]) {
        // `-c commit.gpgsign=false` overrides any global signing config so
        // contributors with commit signing enabled aren't prompted to sign
        // throwaway commits in these temp repos.
        // `-c safe.bareRepository=all` allows commands run inside bare test
        // repositories to work on systems with `safe.bareRepository=explicit`.
        let output = Command::new("git")
            .current_dir(workdir)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultRefFormat=files",
                "-c",
                "safe.bareRepository=all",
            ])
            .args(args)
            .output()
            .expect("failed to run git");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn should_discover_worktree_with_relativeworktrees_extension() {
        // given: a bare clone with `extensions.relativeworktrees = true` set
        // and a worktree linked to it. This is the on-disk state git 2.48+
        // produces with `worktree.useRelativePaths`. Without
        // `set_extensions(["relativeworktrees"])` libgit2 refuses to open the
        // worktree at all, surfacing as "Not a repository" in tuicr.
        let temp = tempfile::tempdir().expect("temp dir");
        let source = temp.path().join("source");
        let bare = temp.path().join("bare.git");
        let worktree = temp.path().join("wt");

        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q", "-b", "main"]);
        git(&source, &["config", "user.email", "test@example.com"]);
        git(&source, &["config", "user.name", "Test User"]);
        fs::write(source.join("README"), "hello\n").unwrap();
        git(&source, &["add", "README"]);
        git(&source, &["commit", "-q", "-m", "init"]);

        git(
            temp.path(),
            &[
                "clone",
                "--bare",
                "-q",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        // The extension declaration is the gate libgit2 enforces. Setting
        // this alone reproduces the failure regardless of the local git
        // version — `worktree.useRelativePaths` (git 2.48+) is what writes
        // this in real-world setups. `core.repositoryFormatVersion = 1` is
        // required to opt into the `extensions.*` namespace at all.
        git(&bare, &["config", "core.repositoryFormatVersion", "1"]);
        git(&bare, &["config", "extensions.relativeworktrees", "true"]);
        git(
            &bare,
            &["worktree", "add", "-q", worktree.to_str().unwrap()],
        );

        // when
        let backend = Libgit2Backend::discover_from(&worktree, DiffWhitespaceMode::Normal, true)
            .expect("worktree with relativeworktrees extension should open");

        // then
        assert_eq!(backend.info().vcs_type, VcsType::Git);
        assert!(
            backend.repo.workdir().is_some(),
            "worktree must report a workdir"
        );
    }

    #[test]
    fn should_resolve_worktree_for_separate_git_dir() {
        // given: `git init --separate-git-dir` stores the Git directory beside
        // the worktree and links them with a `.git` gitfile. Reopening the
        // resolved Git directory loses that link, so libgit2 falls back to the
        // Git directory's parent as the worktree.
        let temp = tempfile::tempdir().expect("temp dir");
        let git_dir = temp.path().join("repo.git");
        let worktree = temp.path().join("repo");

        git(
            temp.path(),
            &[
                "init",
                "-q",
                "-b",
                "main",
                "--separate-git-dir",
                git_dir.to_str().unwrap(),
                worktree.to_str().unwrap(),
            ],
        );
        git(&worktree, &["config", "user.email", "test@example.com"]);
        git(&worktree, &["config", "user.name", "Test User"]);
        fs::write(worktree.join("a.txt"), "a\n").unwrap();
        git(&worktree, &["add", "a.txt"]);
        git(&worktree, &["commit", "-q", "-m", "a.txt"]);
        fs::write(worktree.join("b.txt"), "b\n").unwrap();
        fs::create_dir_all(worktree.join("nested")).unwrap();

        // when
        let backend = Libgit2Backend::discover_from(&worktree, DiffWhitespaceMode::Normal, true)
            .expect("separate-git-dir worktree should open");
        let nested = Libgit2Backend::discover_from(
            &worktree.join("nested"),
            DiffWhitespaceMode::Normal,
            true,
        )
        .expect("nested path should open");

        // then
        assert_eq!(
            backend.info().root_path.canonicalize().unwrap(),
            worktree.canonicalize().unwrap(),
            "worktree must not resolve to the Git directory's parent"
        );
        assert_eq!(
            nested.info().root_path.canonicalize().unwrap(),
            worktree.canonicalize().unwrap(),
        );

        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::plain())
            .expect("working tree diff");
        assert_eq!(files.len(), 1, "only the untracked file should change");
        assert_eq!(files[0].display_path(), Path::new("b.txt"));
    }
}
