use std::collections::{HashMap, HashSet};
use std::fs::{File, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ignore::WalkBuilder;

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::syntax::SyntaxHighlighter;

use super::traits::{VcsBackend, VcsInfo, VcsType, WorkingCopyModel};
use crate::vcs::{enhance_with_full_file_highlight, slice_context_lines};

/// A backend for reviewing files outside of a VCS repository (`--file`)
/// and for the whole-repo `--all-files` mode.
///
/// `Single` and `Directory` modes render each line with
/// `LineOrigin::Addition` and a `@@ -0,0 +1,N @@` hunk header (new-file
/// diff shape). `Pristine` mode renders each line with
/// `LineOrigin::Context` and a `@@ -1,N +1,N @@` hunk header.
///
/// Directory mode walks the tree with `ignore::WalkBuilder`, honoring
/// `.gitignore`, `.tuicrignore`, the user's global git excludes, hidden
/// entries, and symlink boundaries. Binary and unreadable files are
/// skipped silently when the diff is loaded, so each file is read once.
/// Pristine mode skips the walker and accepts a
/// pre-enumerated path list (from [`VcsBackend::list_tracked_paths`]).
pub struct FileBackend {
    info: VcsInfo,
    /// The root's canonical path when the review was opened. Files stay confined
    /// to it even if the root itself is replaced by a symlink later.
    canonical_root: PathBuf,
    /// Absolute paths of every candidate file, in the order the diff lists
    /// them, paired with the size recorded at discovery time (the fallback
    /// when the load-time stat fails). Binary files are still in here; see
    /// `excluded`.
    files: Vec<(PathBuf, u64)>,
    /// Indices into `files` that were binary or unreadable on the first load
    /// of a directory or pristine backend. Reloads leave them out even if
    /// they have become text since.
    excluded: OnceLock<HashSet<usize>>,
    /// Which entry point built this backend. Controls per-line rendering
    /// (addition coloring vs context) and the hunk-header math.
    mode: FileMode,
    /// Line counts from the last load, keyed by relative path, so
    /// [`VcsBackend::file_line_count`] need not re-read an unchanged file.
    line_counts: Mutex<HashMap<PathBuf, LineCount>>,
}

/// A file's line count and the on-disk identity it was counted from.
struct LineCount {
    identity: Vec<u8>,
    lines: u32,
}

/// A text file opened for review.
struct OpenedFile {
    handle: File,
    /// The sniff window; `handle` is positioned after it.
    head: Vec<u8>,
    /// Taken from `handle` before anything was read.
    metadata: Option<Metadata>,
}

struct LoadedFile {
    diff: DiffFile,
    line_count: Option<LineCount>,
}

/// How a [`FileBackend`] was constructed. Determines rendering semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileMode {
    /// Single file passed via `--file <path>`. Renders as a new-file
    /// addition diff (`@@ -0,0 +1,N @@`, `LineOrigin::Addition`).
    Single,
    /// Directory walked via `ignore::WalkBuilder` from `--file <dir>`.
    /// Same rendering as `Single`; only the entry point differs.
    Directory,
    /// Whole-repo annotation surface from `--all-files`. Renders as
    /// context (`@@ -1,N +1,N @@`, `LineOrigin::Context`) so the user
    /// reads pristine source instead of a synthetic addition diff.
    Pristine,
}

/// Files larger than this are added to the diff list as `is_too_large` so the
/// UI can show a placeholder instead of loading them. Matches
/// `MAX_UNTRACKED_FILE_SIZE` in `vcs/git/diff.rs` so behavior is consistent
/// across backends.
const MAX_FILE_BYTES: u64 = 10 * 1_024 * 1_024;

/// Bytes inspected when classifying a file as text vs. binary.
const BINARY_SNIFF_BYTES: usize = 8192;

/// Upper bound on threads loading files at once.
const MAX_LOAD_WORKERS: usize = 8;

impl FileBackend {
    /// Create a new `FileBackend` for the given file or directory path
    /// (the `--file <path>` entry point).
    ///
    /// # Errors
    ///
    /// Returns [`TuicrError::Io`] if `path` cannot be canonicalized or is
    /// neither a file nor a directory. Returns [`TuicrError::NoChanges`]
    /// when a directory walk surfaces zero text files after binary
    /// filtering.
    pub fn new(path: &str) -> Result<Self> {
        let canonical = std::fs::canonicalize(path).map_err(|e| {
            TuicrError::Io(std::io::Error::new(
                e.kind(),
                format!("Cannot open '{}': {}", path, e),
            ))
        })?;

        let metadata = std::fs::metadata(&canonical)?;

        let (root_path, files, mode) = if metadata.is_file() {
            let root = canonical.parent().unwrap_or(Path::new("/")).to_path_buf();
            (root, vec![(canonical, metadata.len())], FileMode::Single)
        } else if metadata.is_dir() {
            let files = collect_files(&canonical);
            if !contains_text_file(&canonical, &files) {
                return Err(TuicrError::NoChanges);
            }
            (canonical, files, FileMode::Directory)
        } else {
            return Err(TuicrError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("'{}' is not a file or directory", path),
            )));
        };

        let head_commit = match mode {
            FileMode::Single => single_file_session_identity(&files[0].0),
            FileMode::Directory => "file".to_string(),
            FileMode::Pristine => unreachable!("pristine mode uses new_pristine"),
        };
        let info = VcsInfo {
            root_path: root_path.clone(),
            head_commit,
            branch_name: None,
            vcs_type: VcsType::File,
        };

        Ok(Self {
            info,
            canonical_root: root_path,
            files,
            excluded: OnceLock::new(),
            mode,
            line_counts: Mutex::default(),
        })
    }

    pub(crate) fn mode(&self) -> FileMode {
        self.mode
    }

    /// Create a [`FileBackend`] in pristine mode from a pre-enumerated
    /// list of absolute paths under `root` (the `--all-files` entry
    /// point).
    ///
    /// Skips the `ignore::WalkBuilder` step entirely: the caller has
    /// already decided what should be included (from
    /// [`VcsBackend::list_tracked_paths`]). Each path is `stat`-ed for its
    /// size and the set is stored sorted; binary files are dropped when the
    /// diff is loaded. The session keying happens upstream, so this
    /// constructor only handles the backend state.
    ///
    /// # Errors
    ///
    /// Returns [`TuicrError::NoChanges`] when every path was filtered
    /// out (all binary, all unreadable, or the input list was empty).
    /// Returns [`TuicrError::Io`] when a non-recoverable filesystem
    /// error occurs while stat-ing a path that the caller claimed
    /// exists.
    pub fn new_pristine(paths: Vec<PathBuf>, root: PathBuf) -> Result<Self> {
        let mut files: Vec<(PathBuf, u64)> = Vec::with_capacity(paths.len());
        for path in paths {
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.file_type().is_file() {
                continue;
            }
            files.push((path, metadata.len()));
        }

        files.sort();

        let canonical_root = canonical_or_self(&root);
        if !contains_text_file(&canonical_root, &files) {
            return Err(TuicrError::NoChanges);
        }

        let info = VcsInfo {
            root_path: root,
            head_commit: "file".to_string(),
            branch_name: None,
            vcs_type: VcsType::File,
        };

        Ok(Self {
            info,
            canonical_root,
            files,
            excluded: OnceLock::new(),
            mode: FileMode::Pristine,
            line_counts: Mutex::default(),
        })
    }

    fn build_diff_file_for_path(
        &self,
        highlighter: &SyntaxHighlighter,
        abs_path: &Path,
        opened: OpenedFile,
        discovered_size: u64,
    ) -> Option<LoadedFile> {
        let OpenedFile {
            mut handle,
            head: mut bytes,
            metadata,
        } = opened;
        // The file may have grown or shrunk since discovery (`:e` reuses this
        // backend), so the ceiling applies to the size now; the cached one is
        // only a fallback when the stat fails.
        let file_size = metadata.as_ref().map_or(discovered_size, |m| m.len());

        // Relative path from root (just the filename in single-file mode)
        let rel_path = abs_path
            .strip_prefix(&self.info.root_path)
            .unwrap_or(abs_path)
            .to_path_buf();

        if file_size > MAX_FILE_BYTES {
            let hunks: Vec<DiffHunk> = Vec::new();
            let identity = metadata
                .as_ref()
                .map(crate::vcs::large_file_identity)
                .unwrap_or_default();
            let content_hash = DiffFile::compute_identity_hash(&hunks, &[&identity]);
            return Some(LoadedFile {
                diff: DiffFile {
                    old_path: None,
                    new_path: Some(rel_path),
                    status: FileStatus::Added,
                    hunks,
                    is_binary: false,
                    is_too_large: true,
                    is_commit_message: false,
                    content_hash,
                },
                line_count: None,
            });
        }

        handle.read_to_end(&mut bytes).ok()?;
        let content = String::from_utf8(bytes).ok()?;
        let lines: Vec<&str> = content.lines().collect();
        if lines.is_empty() {
            return None;
        }

        let render_origin = match self.mode {
            FileMode::Pristine => LineOrigin::Context,
            FileMode::Single | FileMode::Directory => LineOrigin::Addition,
        };

        let line_contents: Vec<String> = lines.iter().map(|l| super::tabify(l)).collect();

        // Build DiffLines
        let mut diff_lines = Vec::with_capacity(lines.len());
        for (i, content) in line_contents.iter().enumerate() {
            let line_num = (i + 1) as u32;

            // Pristine context lines need both old_lineno and new_lineno
            // populated so the side-by-side and unified renderers walk the
            // gutter math correctly.
            let old_lineno = match self.mode {
                FileMode::Pristine => Some(line_num),
                FileMode::Single | FileMode::Directory => None,
            };

            diff_lines.push(DiffLine {
                origin: render_origin,
                content: content.clone(),
                old_lineno,
                new_lineno: Some(line_num),
                raw_content: lines[i].contains('\t').then(|| lines[i].to_string()),
                highlighted_spans: None,
                stage: None,
            });
        }

        let total_lines = lines.len() as u32;
        let (hunk_header, old_start, old_count) = match self.mode {
            FileMode::Pristine => (
                format!("@@ -1,{0} +1,{0} @@", total_lines),
                1u32,
                total_lines,
            ),
            FileMode::Single | FileMode::Directory => {
                (format!("@@ -0,0 +1,{} @@", total_lines), 0u32, 0u32)
            }
        };

        let file_status = match self.mode {
            FileMode::Pristine => FileStatus::Modified,
            FileMode::Single | FileMode::Directory => FileStatus::Added,
        };

        let hunk = DiffHunk {
            header: hunk_header,
            lines: diff_lines,
            old_start,
            old_count,
            new_start: 1,
            new_count: total_lines,
        };

        let hunks = vec![hunk];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        let mut file = DiffFile {
            old_path: None,
            new_path: Some(rel_path),
            status: file_status,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        };
        // Render-time coloring skips container grammars (Vue, Svelte, ...),
        // so color them here from the content already read.
        enhance_with_full_file_highlight(
            std::slice::from_mut(&mut file),
            highlighter,
            |_| None,
            |_| Some(content.clone()),
        );
        // Cache the count only if the file held still while it was read. The
        // identity needs inode and ctime to catch a same-size rewrite with the
        // mtime restored, so elsewhere the count is always read again.
        let identity = |m: &Metadata| crate::vcs::large_file_identity(m);
        let before = metadata.as_ref().map(identity);
        let after = handle.metadata().ok().as_ref().map(identity);
        let line_count = before
            .filter(|before| cfg!(unix) && after.as_ref() == Some(before))
            .map(|identity| LineCount {
                identity,
                lines: total_lines,
            });
        Some(LoadedFile {
            diff: file,
            line_count,
        })
    }

    /// Load every file on a bounded set of threads, the caller's among them.
    /// The result keeps the order of `self.files`, whichever thread finishes
    /// first.
    fn load_files(&self, highlighter: &SyntaxHighlighter) -> Vec<LoadedFile> {
        let workers = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(MAX_LOAD_WORKERS)
            .min(self.files.len());
        let next = AtomicUsize::new(0);
        let excluded = self.excluded.get();
        let work = || {
            let mut loaded = Vec::new();
            let mut unopened = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some((path, size)) = self.files.get(index) else {
                    return (loaded, unopened);
                };
                if excluded.is_some_and(|excluded| excluded.contains(&index)) {
                    continue;
                }
                let Some(opened) = open_text_file(&self.canonical_root, path) else {
                    unopened.push(index);
                    continue;
                };
                if let Some(file) = self.build_diff_file_for_path(highlighter, path, opened, *size)
                {
                    loaded.push((index, file));
                }
            }
        };

        let (mut loaded, unopened) = std::thread::scope(|scope| {
            // A thread the OS refuses to start leaves its share of the queue
            // to the others.
            let handles: Vec<_> = (1..workers)
                .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, work).ok())
                .collect();
            let (mut loaded, mut unopened) = work();
            for handle in handles {
                let (more_loaded, more_unopened) = handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                loaded.extend(more_loaded);
                unopened.extend(more_unopened);
            }
            (loaded, unopened)
        });
        // `--file <path>` names its one file, so it is retried on every load.
        if self.mode != FileMode::Single {
            self.excluded.get_or_init(|| unopened.into_iter().collect());
        }
        loaded.sort_unstable_by_key(|(index, _)| *index);
        loaded.into_iter().map(|(_, file)| file).collect()
    }
}

impl FileBackend {
    fn resolve_confined_file(&self, file_path: &Path) -> Option<PathBuf> {
        confined_file(&self.canonical_root, &self.info.root_path.join(file_path))
    }
}

fn canonical_or_self(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// The canonical path of the regular file `path`, or `None` when it is
/// anything else, such as a symlink, or lies outside `canonical_root`.
fn confined_file(canonical_root: &Path, path: &Path) -> Option<PathBuf> {
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    canonical.starts_with(canonical_root).then_some(canonical)
}

/// Open the regular file `path` for reading, under the same rules as
/// [`confined_file`]. The path was listed earlier, so by now a symlink or a FIFO
/// may have taken its place, even between the check and the open.
fn open_confined_file(canonical_root: &Path, path: &Path) -> Option<File> {
    let canonical = confined_file(canonical_root, path)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Opening a FIFO without `O_NONBLOCK` waits for a writer.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let handle = options.open(canonical).ok()?;
    handle.metadata().ok()?.is_file().then_some(handle)
}

impl VcsBackend for FileBackend {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::Snapshot
    }

    fn get_working_tree_diff(&self, highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        let mut line_counts = HashMap::new();
        let diff_files: Vec<DiffFile> = self
            .load_files(highlighter)
            .into_iter()
            .map(|LoadedFile { diff, line_count }| {
                if let (Some(path), Some(count)) = (&diff.new_path, line_count) {
                    line_counts.insert(path.clone(), count);
                }
                diff
            })
            .collect();
        *self
            .line_counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = line_counts;

        if diff_files.is_empty() {
            return Err(TuicrError::NoChanges);
        }

        Ok(diff_files)
    }

    fn fetch_context_lines(
        &self,
        file_path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
        start_line: u32,
        end_line: u32,
    ) -> Result<Vec<DiffLine>> {
        if start_line > end_line || start_line == 0 {
            return Ok(Vec::new());
        }

        let Some(canonical) = self.resolve_confined_file(file_path) else {
            return Ok(Vec::new());
        };

        let content = std::fs::read_to_string(&canonical)?;
        Ok(slice_context_lines(&content, start_line, end_line))
    }

    fn file_line_count(
        &self,
        file_path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> Result<u32> {
        let Some(canonical) = self.resolve_confined_file(file_path) else {
            return Err(TuicrError::VcsCommand(format!(
                "failed to read {} from the working tree",
                file_path.to_string_lossy()
            )));
        };
        if let Some(count) = self
            .line_counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(file_path)
            && std::fs::metadata(&canonical)
                .is_ok_and(|m| crate::vcs::large_file_identity(&m) == count.identity)
        {
            return Ok(count.lines);
        }
        let content = std::fs::read_to_string(&canonical)?;
        Ok(content.lines().count() as u32)
    }
}

fn single_file_session_identity(path: &Path) -> String {
    let hash = crate::hash::fnv1a_64(path.as_os_str().as_encoded_bytes());
    format!("{hash:016x}")
}

fn collect_files(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut builder = WalkBuilder::new(root);
    builder
        .require_git(false)
        .add_custom_ignore_filename(".tuicrignore");

    let mut files: Vec<(PathBuf, u64)> = builder
        .build()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_some_and(|ft| ft.is_file()))
        .filter_map(|entry| {
            let size = entry.metadata().ok()?.len();
            Some((entry.into_path(), size))
        })
        .collect();

    files.sort();
    files
}

/// Open `path` and read its sniff window. `None` when the file is binary,
/// unreadable or no longer a regular file under `canonical_root`.
fn open_text_file(canonical_root: &Path, path: &Path) -> Option<OpenedFile> {
    let handle = open_confined_file(canonical_root, path)?;
    let metadata = handle.metadata().ok();
    let mut head = Vec::new();
    (&handle)
        .take(BINARY_SNIFF_BYTES as u64)
        .read_to_end(&mut head)
        .ok()?;
    (!head.contains(&0)).then_some(OpenedFile {
        handle,
        head,
        metadata,
    })
}

/// Whether there is anything to review, stopping at the first text file.
fn contains_text_file(canonical_root: &Path, files: &[(PathBuf, u64)]) -> bool {
    files
        .iter()
        .any(|(path, _)| open_text_file(canonical_root, path).is_some())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::syntax::SyntaxHighlighter;

    fn highlighter() -> SyntaxHighlighter {
        SyntaxHighlighter::default()
    }

    #[test]
    fn should_report_a_snapshot_in_every_file_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "hello\n").unwrap();

        let single = FileBackend::new(path.to_str().unwrap()).unwrap();
        let directory = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        let pristine =
            FileBackend::new_pristine(vec![path.clone()], dir.path().to_path_buf()).unwrap();

        for backend in [single, directory, pristine] {
            assert_eq!(backend.working_copy_model(), WorkingCopyModel::Snapshot);
            crate::vcs::traits::assert_revision_drafts_unsupported(&backend);
        }
    }

    #[test]
    fn container_grammar_file_is_colored_in_single_file_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("App.vue");
        fs::write(
            &path,
            "<template>\n  <p>hi</p>\n</template>\n<script>\nexport default { name: 'a' }\n</script>\n",
        )
        .unwrap();

        let backend = FileBackend::new(path.to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert!(
            diffs[0].hunks[0]
                .lines
                .iter()
                .all(|l| l.highlighted_spans.is_some())
        );
    }

    #[test]
    fn file_that_grew_past_the_ceiling_after_discovery_is_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grow.txt");
        fs::write(&path, "small\n").unwrap();
        let backend = FileBackend::new(path.to_str().unwrap()).unwrap();

        fs::write(&path, "x\n".repeat(MAX_FILE_BYTES as usize / 2 + 1)).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert!(diffs[0].is_too_large);
    }

    #[test]
    fn two_versions_of_a_too_large_file_hash_differently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.log");
        fs::write(&path, "x".repeat(MAX_FILE_BYTES as usize + 1)).unwrap();
        let backend = FileBackend::new(path.to_str().unwrap()).unwrap();
        let hashes: Vec<_> = [1, 2]
            .into_iter()
            .map(|extra| {
                fs::write(&path, "x".repeat(MAX_FILE_BYTES as usize + extra)).unwrap();
                let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();
                assert!(diffs[0].is_too_large);
                diffs[0].content_hash
            })
            .collect();

        assert_ne!(hashes[0], hashes[1], "too-large versions share a hash");
    }

    #[test]
    fn file_that_shrank_below_the_ceiling_after_discovery_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shrink.txt");
        fs::write(&path, "x".repeat(MAX_FILE_BYTES as usize + 1)).unwrap();
        let backend = FileBackend::new(path.to_str().unwrap()).unwrap();

        fs::write(&path, "short\n").unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert!(!diffs[0].is_too_large);
        assert_eq!(diffs[0].hunks[0].lines.len(), 1);
    }

    #[test]
    fn single_file_mode_returns_one_diff_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hello.txt");
        fs::write(&path, "alpha\nbeta\n").unwrap();

        let backend = FileBackend::new(path.to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(diffs.len(), 1);
        assert_eq!(
            diffs[0].new_path.as_deref().unwrap(),
            Path::new("hello.txt")
        );
        assert_eq!(diffs[0].hunks[0].lines.len(), 2);
    }

    #[test]
    fn single_file_session_identity_distinguishes_siblings_and_ignores_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path_a = dir.path().join("a.md");
        let path_b = dir.path().join("b.md");
        fs::write(&path_a, "first").unwrap();
        fs::write(&path_b, "second").unwrap();

        let identity_a = FileBackend::new(path_a.to_str().unwrap())
            .unwrap()
            .info()
            .head_commit
            .clone();
        let identity_b = FileBackend::new(path_b.to_str().unwrap())
            .unwrap()
            .info()
            .head_commit
            .clone();

        assert_ne!(identity_a, identity_b);
        fs::write(&path_a, "changed contents").unwrap();
        let changed_identity_a = FileBackend::new(path_a.to_str().unwrap())
            .unwrap()
            .info()
            .head_commit
            .clone();
        assert_eq!(identity_a, changed_identity_a);
    }

    #[test]
    fn single_file_session_identity_uses_canonical_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("review.md");
        fs::write(&path, "content").unwrap();
        let alias = dir.path().join(".").join("review.md");

        let direct = FileBackend::new(path.to_str().unwrap())
            .unwrap()
            .info()
            .head_commit
            .clone();
        let aliased = FileBackend::new(alias.to_str().unwrap())
            .unwrap()
            .info()
            .head_commit
            .clone();

        assert_eq!(direct, aliased);
    }

    #[test]
    fn single_file_session_identity_preserves_canonical_path_case() {
        let upper = single_file_session_identity(Path::new("C:\\review\\A.md"));
        let lower = single_file_session_identity(Path::new("C:\\review\\a.md"));

        assert_ne!(upper, lower);
    }

    #[test]
    fn moving_a_single_file_changes_its_session_identity() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.md");
        let moved = dir.path().join("moved.md");
        fs::write(&original, "content").unwrap();
        let original_identity = FileBackend::new(original.to_str().unwrap())
            .unwrap()
            .info()
            .head_commit
            .clone();

        fs::rename(&original, &moved).unwrap();
        let moved_identity = FileBackend::new(moved.to_str().unwrap())
            .unwrap()
            .info()
            .head_commit
            .clone();

        assert_ne!(original_identity, moved_identity);
    }

    #[test]
    fn directory_mode_keeps_legacy_session_identity() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.md"), "content").unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();

        assert_eq!(backend.info().head_commit, "file");
    }

    #[test]
    fn directory_mode_walks_and_respects_gitignore() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(dir.path().join("kept.txt"), "hello\n").unwrap();
        fs::write(dir.path().join("ignored.txt"), "skip me\n").unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        let names: Vec<_> = diffs
            .iter()
            .map(|d| d.new_path.as_ref().unwrap().to_string_lossy().into_owned())
            .collect();

        assert_eq!(names, vec!["kept.txt"]);
    }

    #[test]
    fn directory_mode_skips_binary_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("binary.bin"), [0u8, 1, 2, 3, 0, 4]).unwrap();

        let result = FileBackend::new(dir.path().to_str().unwrap());
        assert!(matches!(result, Err(TuicrError::NoChanges)));
    }

    #[test]
    fn directory_mode_preserves_relative_paths_for_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("nested");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("inner.txt"), "x\n").unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(diffs.len(), 1);
        assert_eq!(
            diffs[0].new_path.as_deref().unwrap(),
            Path::new("nested/inner.txt")
        );
    }

    // ---------- Pristine-mode regression tests ----------

    #[test]
    fn pristine_diff_uses_context_origin_and_one_indexed_hunk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hello.rs").canonicalize_lazy(dir.path());
        fs::write(
            &path,
            "fn main() {}\nlet x = 1;\nlet y = 2;\nlet z = 3;\nlet w = 4;\n",
        )
        .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let backend = FileBackend::new_pristine(vec![path.clone()], root).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(diffs.len(), 1);
        let hunk = &diffs[0].hunks[0];
        assert_eq!(hunk.header, "@@ -1,5 +1,5 @@");
        assert_eq!(hunk.old_start, 1);
        assert_eq!(hunk.old_count, 5);
        assert_eq!(hunk.new_start, 1);
        assert_eq!(hunk.new_count, 5);
        assert!(hunk.lines.iter().all(|l| l.origin == LineOrigin::Context));
        assert!(hunk.lines.iter().all(|l| l.old_lineno.is_some()));
        assert!(hunk.lines.iter().all(|l| l.new_lineno.is_some()));
        assert_eq!(diffs[0].status, FileStatus::Modified);
    }

    #[test]
    fn directory_mode_still_uses_addition_origin() {
        // Regression: pristine mode must not bleed back into the existing
        // `--file <dir>` directory-mode rendering.
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "alpha\nbeta\n").unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(diffs.len(), 1);
        let hunk = &diffs[0].hunks[0];
        assert_eq!(hunk.header, "@@ -0,0 +1,2 @@");
        assert!(hunk.lines.iter().all(|l| l.origin == LineOrigin::Addition));
        assert!(hunk.lines.iter().all(|l| l.old_lineno.is_none()));
        assert_eq!(diffs[0].status, FileStatus::Added);
    }

    #[test]
    fn pristine_filters_binary_files() {
        let dir = tempfile::tempdir().unwrap();
        let text_path = dir.path().join("text.txt").canonicalize_lazy(dir.path());
        let bin_path = dir.path().join("bin.bin").canonicalize_lazy(dir.path());
        fs::write(&text_path, "hello\n").unwrap();
        fs::write(&bin_path, [0u8, 1, 2, 3, 0, 4]).unwrap();

        let root = dir.path().canonicalize().unwrap();
        let backend = FileBackend::new_pristine(vec![text_path.clone(), bin_path], root).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].new_path.as_deref().unwrap(), Path::new("text.txt"));
    }

    #[test]
    fn pristine_fetch_context_resolves_per_file() {
        use crate::model::FileStatus;

        let dir = tempfile::tempdir().unwrap();
        let path_a = dir.path().join("a.txt").canonicalize_lazy(dir.path());
        let path_b = dir.path().join("b.txt").canonicalize_lazy(dir.path());
        fs::write(&path_a, "alpha-1\nalpha-2\nalpha-3\n").unwrap();
        fs::write(&path_b, "beta-1\nbeta-2\nbeta-3\n").unwrap();

        let root = dir.path().canonicalize().unwrap();
        let backend = FileBackend::new_pristine(vec![path_a, path_b], root).unwrap();

        let lines = backend
            .fetch_context_lines(Path::new("b.txt"), FileStatus::Modified, None, 1, 3)
            .unwrap();

        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| l.content.starts_with("beta-")));
        assert!(lines.iter().all(|l| l.origin == LineOrigin::Context));
    }

    #[test]
    fn pristine_fetch_context_rejects_path_escape() {
        use crate::model::FileStatus;

        let outer = tempfile::tempdir().unwrap();
        let outer_canon = outer.path().canonicalize().unwrap();
        let secret = outer_canon.join("secret.txt");
        fs::write(&secret, "TOP_SECRET\n").unwrap();

        let repo = outer_canon.join("repo");
        fs::create_dir(&repo).unwrap();
        let kept = repo.join("kept.txt");
        fs::write(&kept, "ok\n").unwrap();

        let backend = FileBackend::new_pristine(vec![kept], repo.clone()).unwrap();
        let lines = backend
            .fetch_context_lines(Path::new("../secret.txt"), FileStatus::Modified, None, 1, 1)
            .unwrap();
        assert!(
            lines.is_empty(),
            "fetch_context_lines must not read files outside the configured root"
        );
        assert!(
            backend
                .file_line_count(Path::new("../secret.txt"), FileStatus::Modified, None)
                .is_err(),
            "file_line_count must not read files outside the configured root"
        );
    }

    #[cfg(unix)]
    #[test]
    fn pristine_rejects_symlinks_in_context_and_line_count() {
        use crate::model::FileStatus;
        use std::os::unix::fs::symlink;

        let outer = tempfile::tempdir().unwrap();
        let outer_canon = outer.path().canonicalize().unwrap();
        let secret = outer_canon.join("secret.txt");
        fs::write(&secret, "TOP_SECRET\nline 2\n").unwrap();

        let repo = outer_canon.join("repo");
        fs::create_dir(&repo).unwrap();
        let kept = repo.join("kept.txt");
        fs::write(&kept, "ok\n").unwrap();
        let internal_link = repo.join("link_inside.txt");
        symlink(&kept, &internal_link).unwrap();
        let external_link = repo.join("link_outside.txt");
        symlink(&secret, &external_link).unwrap();

        let backend = FileBackend::new_pristine(vec![kept], repo).unwrap();
        assert!(
            backend
                .fetch_context_lines(
                    Path::new("link_inside.txt"),
                    FileStatus::Modified,
                    None,
                    1,
                    1
                )
                .unwrap()
                .is_empty(),
            "fetch_context_lines must not follow symlinks"
        );
        assert!(
            backend
                .file_line_count(Path::new("link_outside.txt"), FileStatus::Modified, None)
                .is_err(),
            "file_line_count must not follow symlinks"
        );
    }

    // ---------- Single-read, parallel loading ----------

    fn names(diffs: &[DiffFile]) -> Vec<String> {
        diffs
            .iter()
            .map(|d| d.display_path().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn parallel_load_keeps_path_order_and_skips_unreviewable_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut paths = Vec::new();
        let mut expected = Vec::new();
        for i in 0..200usize {
            let name = format!("f{i:03}.txt");
            let path = root.join(&name);
            // Uneven sizes so workers finish out of order.
            let lines = if i % 17 == 0 { 2000 } else { i % 5 + 1 };
            match i % 8 {
                1 => fs::write(&path, [b'a', 0, b'b']).unwrap(),
                2 => fs::write(&path, "").unwrap(),
                3 => fs::write(&path, [b'o', b'k', b'\n', 0xff, 0xfe]).unwrap(),
                _ => {
                    fs::write(&path, format!("{i}\n").repeat(lines)).unwrap();
                    expected.push((name, i, lines));
                }
            }
            paths.push(path);
        }
        paths.push(root.join("missing.txt"));
        paths.reverse();

        let backend = FileBackend::new_pristine(paths, root).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(diffs.len(), expected.len());
        for (diff, (name, i, lines)) in diffs.iter().zip(&expected) {
            assert_eq!(diff.display_path(), Path::new(name));
            assert_eq!(diff.hunks[0].lines.len(), *lines);
            assert_eq!(diff.hunks[0].lines[0].content, i.to_string());
            assert_eq!(
                diff.content_hash,
                DiffFile::compute_content_hash(&diff.hunks)
            );
        }
    }

    #[test]
    fn invalid_utf8_past_the_sniff_window_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let mut late = vec![b'a'; BINARY_SNIFF_BYTES + 10];
        late.push(0xff);
        fs::write(dir.path().join("late.txt"), late).unwrap();
        fs::write(dir.path().join("ok.txt"), "ok\n").unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(names(&diffs), ["ok.txt"]);
    }

    #[test]
    fn multibyte_character_across_the_sniff_boundary_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let content = format!("{}é tail", "a".repeat(BINARY_SNIFF_BYTES - 1));
        fs::write(dir.path().join("split.txt"), &content).unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(diffs[0].hunks[0].lines[0].content, content);
    }

    #[test]
    fn too_large_binary_is_skipped_and_too_large_text_is_listed_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let big = MAX_FILE_BYTES as usize + 1;
        fs::write(dir.path().join("a.bin"), vec![0u8; big]).unwrap();
        fs::write(dir.path().join("b.log"), "x".repeat(big)).unwrap();
        fs::write(dir.path().join("c.txt"), "c\n").unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(names(&diffs), ["b.log", "c.txt"]);
        assert!(diffs[0].is_too_large);
    }

    #[test]
    fn pristine_with_no_text_file_reports_no_changes() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("a.bin");
        fs::write(&binary, [0u8]).unwrap();

        let result = FileBackend::new_pristine(
            vec![binary, dir.path().join("missing")],
            dir.path().to_path_buf(),
        );

        assert!(matches!(result, Err(TuicrError::NoChanges)));
    }

    #[test]
    fn only_empty_files_report_no_changes_on_load() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("empty.txt"), "").unwrap();

        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();

        assert!(matches!(
            backend.get_working_tree_diff(&highlighter()),
            Err(TuicrError::NoChanges)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn pristine_load_leaves_symlinks_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let kept = root.join("kept.txt");
        fs::write(&kept, "ok\n").unwrap();
        let link = root.join("link.txt");
        std::os::unix::fs::symlink(&kept, &link).unwrap();

        let backend = FileBackend::new_pristine(vec![link, kept], root).unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(names(&diffs), ["kept.txt"]);
    }

    #[test]
    fn line_count_follows_the_file_after_it_changes_or_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "one\ntwo\n").unwrap();
        let backend = FileBackend::new(dir.path().to_str().unwrap()).unwrap();
        backend.get_working_tree_diff(&highlighter()).unwrap();
        let count = || backend.file_line_count(Path::new("a.txt"), FileStatus::Modified, None);

        assert_eq!(count().unwrap(), 2);
        fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(count().unwrap(), 3);
        fs::remove_file(&path).unwrap();
        assert!(count().is_err());
    }

    #[test]
    fn a_file_binary_on_first_load_stays_out_after_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let binary = root.join("a.bin");
        let text = root.join("b.txt");
        fs::write(&binary, [0u8]).unwrap();
        fs::write(&text, "b\n").unwrap();

        let directory = FileBackend::new(root.to_str().unwrap()).unwrap();
        let pristine = FileBackend::new_pristine(vec![binary.clone(), text], root.clone()).unwrap();
        for backend in [directory, pristine] {
            fs::write(&binary, [0u8]).unwrap();
            backend.get_working_tree_diff(&highlighter()).unwrap();
            fs::write(&binary, "now text\n").unwrap();
            let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

            assert_eq!(names(&diffs), ["b.txt"]);
        }
    }

    #[test]
    fn a_single_binary_file_is_loaded_once_it_becomes_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        fs::write(&path, [0u8]).unwrap();
        let backend = FileBackend::new(path.to_str().unwrap()).unwrap();
        assert!(backend.get_working_tree_diff(&highlighter()).is_err());

        fs::write(&path, "now text\n").unwrap();
        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();

        assert_eq!(names(&diffs), ["a.bin"]);
    }

    #[cfg(unix)]
    #[test]
    fn should_not_follow_files_replaced_after_discovery() {
        use std::os::unix::fs::symlink;

        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("b.txt"), "secret\n").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        for name in ["a.txt", "b.txt", "c.txt", "sub/b.txt"] {
            fs::write(root.join(name), "text\n").unwrap();
        }
        let backend = FileBackend::new(root.to_str().unwrap()).unwrap();
        assert_eq!(
            backend.get_working_tree_diff(&highlighter()).unwrap().len(),
            4
        );

        // a symlink, a FIFO without a writer, and a symlinked parent directory
        fs::remove_file(root.join("b.txt")).unwrap();
        symlink(outside.path().join("b.txt"), root.join("b.txt")).unwrap();
        fs::remove_file(root.join("c.txt")).unwrap();
        let fifo = std::process::Command::new("mkfifo")
            .arg(root.join("c.txt"))
            .status()
            .unwrap();
        assert!(fifo.success());
        fs::remove_dir_all(root.join("sub")).unwrap();
        symlink(outside.path(), root.join("sub")).unwrap();

        let diffs = backend.get_working_tree_diff(&highlighter()).unwrap();
        assert_eq!(names(&diffs), ["a.txt"]);

        // the reviewed root itself
        fs::write(outside.path().join("a.txt"), "secret\n").unwrap();
        let aside = tempfile::tempdir().unwrap();
        fs::rename(&root, aside.path().join("moved")).unwrap();
        symlink(outside.path(), &root).unwrap();
        assert!(matches!(
            backend.get_working_tree_diff(&highlighter()),
            Err(TuicrError::NoChanges)
        ));
        let a = Path::new("a.txt");
        assert!(backend.file_line_count(a, FileStatus::Added, None).is_err());
        let context = backend.fetch_context_lines(a, FileStatus::Added, None, 1, 1);
        assert!(context.unwrap().is_empty());
        fs::remove_file(&root).unwrap();
    }

    // ---------- Property test for open_text_file ----------

    #[test]
    fn open_text_file_rejects_any_null_in_sniff_window() {
        for trial in [0usize, 1, 100, 8000, BINARY_SNIFF_BYTES, 16_384] {
            // No nulls anywhere within sniff window -> text.
            let dir = tempfile::tempdir().unwrap();
            let text = dir.path().join(format!("text-{trial}.bin"));
            fs::write(&text, vec![b'a'; trial]).unwrap();
            assert!(
                open_text_file(&canonical_or_self(dir.path()), &text).is_some(),
                "no-null content of length {trial} must be classified text (got binary)"
            );
        }

        // A null at any position within the sniff window classifies as binary.
        for null_at in [0usize, 1, 100, BINARY_SNIFF_BYTES - 1] {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join(format!("null-at-{null_at}.bin"));
            let mut content = vec![b'a'; BINARY_SNIFF_BYTES];
            content[null_at] = 0;
            fs::write(&bin, &content).unwrap();
            assert!(
                open_text_file(&canonical_or_self(dir.path()), &bin).is_none(),
                "null at offset {null_at} must classify as binary"
            );
        }

        // A null AFTER the sniff window is NOT detected (by design).
        let dir = tempfile::tempdir().unwrap();
        let bin_after = dir.path().join("null-after-window.bin");
        let mut content = vec![b'a'; BINARY_SNIFF_BYTES + 10];
        content[BINARY_SNIFF_BYTES + 5] = 0;
        fs::write(&bin_after, &content).unwrap();
        assert!(
            open_text_file(&canonical_or_self(dir.path()), &bin_after).is_some(),
            "null past the {BINARY_SNIFF_BYTES}-byte sniff window must NOT be detected"
        );
    }

    // Small helper: turn `dir/foo.txt` into its post-create canonical form,
    // since `new_pristine` expects absolute paths.
    trait CanonicalizeLazy {
        fn canonicalize_lazy(self, base: &Path) -> PathBuf;
    }
    impl CanonicalizeLazy for PathBuf {
        fn canonicalize_lazy(self, base: &Path) -> PathBuf {
            // create parent + file if missing so canonicalize succeeds
            if !self.exists() {
                if let Some(parent) = self.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&self, "");
            }
            self.canonicalize().unwrap_or_else(|_| base.join(self))
        }
    }
}
