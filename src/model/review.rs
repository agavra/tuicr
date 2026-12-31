use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use super::comment::{Comment, LineSide};
use super::diff_types::{DiffFile, FileStatus};
use crate::forge::remote_comments::PrCommentsVisibility;
use crate::forge::traits::PrSessionKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearScope {
    CommentsOnly,
    CommentsAndReviewed,
}

pub(crate) enum CommentLocation {
    Review {
        index: usize,
    },
    File {
        path: PathBuf,
        index: usize,
    },
    Line {
        path: PathBuf,
        line: u32,
        side: LineSide,
        index: usize,
    },
}

/// Reversible serde codec for session paths. Serde's own `PathBuf` impl
/// refuses non-UTF-8 paths, which would make the whole session unsaveable.
/// UTF-8 paths stay plain strings (so existing files read unchanged); on Unix
/// any other path is written as `"\0unix-hex:<hex bytes>"` (a path cannot
/// contain NUL, so the tag is unambiguous) and decoded back to the exact bytes.
pub(crate) mod path_codec {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    const TAG: &str = "\0unix-hex:";

    pub(crate) fn encode(path: &Path) -> String {
        if let Some(s) = path.to_str() {
            return s.to_string();
        }
        #[cfg(unix)]
        {
            use std::fmt::Write;
            use std::os::unix::ffi::OsStrExt;
            let mut out = String::from(TAG);
            for b in path.as_os_str().as_bytes() {
                let _ = write!(out, "{b:02x}");
            }
            out
        }
        #[cfg(not(unix))]
        {
            path.to_string_lossy().into_owned()
        }
    }

    pub(crate) fn decode(s: String) -> PathBuf {
        #[cfg(unix)]
        if let Some(hex) = s.strip_prefix(TAG) {
            use std::os::unix::ffi::OsStringExt;
            let bytes: Option<Vec<u8>> = (0..hex.len() / 2)
                .map(|i| {
                    hex.get(2 * i..2 * i + 2)
                        .and_then(|h| u8::from_str_radix(h, 16).ok())
                })
                .collect();
            if let Some(bytes) = bytes {
                return PathBuf::from(std::ffi::OsString::from_vec(bytes));
            }
        }
        PathBuf::from(s)
    }

    pub fn serialize<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode(path))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
        Ok(decode(String::deserialize(d)?))
    }

    pub mod map {
        use super::*;
        use serde::ser::SerializeMap;

        pub fn serialize<S: Serializer, V: serde::Serialize>(
            map: &HashMap<PathBuf, V>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            let mut out = s.serialize_map(Some(map.len()))?;
            for (k, v) in map {
                out.serialize_entry(&encode(k), v)?;
            }
            out.end()
        }

        pub fn deserialize<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
            d: D,
        ) -> Result<HashMap<PathBuf, V>, D::Error> {
            let raw = HashMap::<String, V>::deserialize(d)?;
            Ok(raw.into_iter().map(|(k, v)| (decode(k), v)).collect())
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "StoredFileReview")]
pub struct FileReview {
    #[serde(with = "path_codec")]
    pub path: PathBuf,
    /// Derived from `reviewed_diffs`: a write from outside the crate would be
    /// overwritten by the next reload or merge, so mark with `toggle_diff_reviewed`.
    pub(crate) reviewed: bool,
    pub status: FileStatus,
    pub file_comments: Vec<Comment>,
    pub line_comments: HashMap<u32, Vec<Comment>>,
    #[serde(default)]
    pub reviewed_hunks: BTreeSet<String>,
    #[serde(default)]
    pub content_hash: Option<u64>,
    /// `DiffFile::content_hash` of every diff of this file marked reviewed,
    /// so a mark made on one commit selection does not cover another one.
    /// `reviewed` still answers for the whole review's diff (`content_hash`).
    #[serde(default)]
    pub(crate) reviewed_diffs: BTreeSet<u64>,
    /// Hunk coverage captured when a whole diff was marked. Kept separate
    /// from explicit hunk marks so unmarking a file does not erase those.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) reviewed_diff_hunks: BTreeMap<u64, BTreeSet<String>>,
}

/// `FileReview` as stored, read through `From` so a file saved before
/// `reviewed_diffs` existed gets its whole-review mark moved into the set.
#[derive(Deserialize)]
struct StoredFileReview {
    #[serde(with = "path_codec")]
    path: PathBuf,
    reviewed: bool,
    status: FileStatus,
    file_comments: Vec<Comment>,
    line_comments: HashMap<u32, Vec<Comment>>,
    #[serde(default)]
    reviewed_hunks: BTreeSet<String>,
    #[serde(default)]
    content_hash: Option<u64>,
    #[serde(default)]
    reviewed_diffs: BTreeSet<u64>,
    #[serde(default)]
    reviewed_diff_hunks: BTreeMap<u64, BTreeSet<String>>,
}

impl From<StoredFileReview> for FileReview {
    fn from(stored: StoredFileReview) -> Self {
        let mut reviewed_diffs = stored.reviewed_diffs;
        if stored.reviewed
            && let Some(content_hash) = stored.content_hash
        {
            reviewed_diffs.insert(content_hash);
        }
        Self {
            path: stored.path,
            reviewed: stored
                .content_hash
                .map_or(stored.reviewed, |h| reviewed_diffs.contains(&h)),
            status: stored.status,
            file_comments: stored.file_comments,
            line_comments: stored.line_comments,
            reviewed_hunks: stored.reviewed_hunks,
            content_hash: stored.content_hash,
            reviewed_diffs,
            reviewed_diff_hunks: stored.reviewed_diff_hunks,
        }
    }
}

impl FileReview {
    pub fn new(path: PathBuf, status: FileStatus, content_hash: u64) -> Self {
        Self {
            path,
            reviewed: false,
            status,
            file_comments: Vec::new(),
            line_comments: HashMap::new(),
            reviewed_hunks: BTreeSet::new(),
            content_hash: Some(content_hash),
            reviewed_diffs: BTreeSet::new(),
            reviewed_diff_hunks: BTreeMap::new(),
        }
    }

    /// Whether the whole review's diff is marked.
    pub fn is_reviewed(&self) -> bool {
        self.reviewed
    }

    /// The set is the source of truth: loading moves a legacy `reviewed` flag into it.
    pub fn is_diff_reviewed(&self, content_hash: u64) -> bool {
        self.reviewed_diffs.contains(&content_hash)
    }

    /// A merge brings in the other side's set, which `reviewed` must follow.
    pub fn derive_reviewed_from_diffs(&mut self) {
        if let Some(content_hash) = self.content_hash {
            self.reviewed = self.reviewed_diffs.contains(&content_hash);
        }
    }

    pub fn toggle_diff_reviewed(&mut self, content_hash: u64) -> bool {
        let reviewed = !self.is_diff_reviewed(content_hash);
        if reviewed {
            self.reviewed_diffs.insert(content_hash);
        } else {
            self.reviewed_diffs.remove(&content_hash);
            self.reviewed_diff_hunks.remove(&content_hash);
        }
        if self.content_hash == Some(content_hash) {
            self.reviewed = reviewed;
        }
        reviewed
    }

    /// Mark the displayed diff without changing the parent review's hash.
    /// Recording its hunks makes a whole-file mark reusable in a later range.
    pub(crate) fn mark_diff_reviewed(&mut self, file: &DiffFile) -> bool {
        let added = self.reviewed_diffs.insert(file.content_hash);
        self.reviewed_diff_hunks.insert(
            file.content_hash,
            file.hunk_review_keys().into_iter().collect(),
        );
        self.derive_reviewed_from_diffs();
        added
    }

    /// Tests mark the whole review's diff as `r` does, keeping `reviewed` and the set in step.
    #[cfg(test)]
    pub(crate) fn mark_reviewed(&mut self) {
        let content_hash = self
            .content_hash
            .expect("a registered file has a content hash");
        if !self.is_diff_reviewed(content_hash) {
            self.toggle_diff_reviewed(content_hash);
        }
    }

    pub fn comment_count(&self) -> usize {
        self.file_comments.len() + self.line_comments.values().map(|v| v.len()).sum::<usize>()
    }

    pub fn add_file_comment(&mut self, comment: Comment) {
        self.file_comments.push(comment);
    }

    pub fn add_line_comment(&mut self, line: u32, comment: Comment) {
        self.line_comments.entry(line).or_default().push(comment);
    }

    pub fn toggle_hunk_reviewed(&mut self, key: String) -> bool {
        if self.reviewed_hunks.contains(&key) {
            self.reviewed_hunks.remove(&key);
            false
        } else {
            self.reviewed_hunks.insert(key);
            true
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum SessionDiffSource {
    #[default]
    WorkingTree,
    Staged,
    Unstaged,
    StagedAndUnstaged,
    CommitRange,
    WorkingTreeAndCommits,
    StagedUnstagedAndCommits,
    /// Remote pull request review. Per-PR identity lives in
    /// `ReviewSession::pr_session_key`; this variant is a discriminator so
    /// the persistence layer can route to PR-specific filename construction.
    PullRequest,
    /// Single-file annotation surface opened with `--file <file>`. The
    /// persisted `base_commit` is a stable hash of the canonical target path.
    File,
    /// Whole-repo annotation surface. Every tracked file is shown in
    /// context-only rendering, sourced from the backend's tracked set
    /// (`VcsBackend::list_tracked_paths`). The persisted
    /// `base_commit` for these sessions starts with `"pristine:"` so the
    /// reload path can match by prefix instead of exact HEAD.
    Pristine,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewSession {
    pub id: String,
    pub version: String,
    #[serde(with = "path_codec")]
    pub repo_path: PathBuf,
    #[serde(default)]
    pub branch_name: Option<String>,
    pub base_commit: String,
    #[serde(default)]
    pub diff_source: SessionDiffSource,
    #[serde(default)]
    pub commit_range: Option<Vec<String>>,
    /// Identity for PR-mode sessions. `None` for local sessions. Default is
    /// `None` so existing local session JSON deserializes unchanged.
    #[serde(default)]
    pub pr_session_key: Option<PrSessionKey>,
    /// Per-session visibility setting for existing remote forge comments.
    /// Only meaningful in PR mode. Defaults to `Unresolved` so a fresh PR
    /// session — or a session saved before this field existed — shows
    /// unresolved threads.
    #[serde(default)]
    pub remote_comments_visibility: PrCommentsVisibility,
    /// Persisted inline commit selector range for PR sessions. Indices
    /// reference the per-head-SHA `pr_commits` list captured at open
    /// time. `None` means "all commits" (or no selector). Older sessions
    /// without this field deserialize as `None`.
    #[serde(default)]
    pub commit_selection_range: Option<(usize, usize)>,
    /// The `-r` expression this review was opened with, so reopening it after
    /// the range resolved to other commits still finds this review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_spec: Option<String>,
    /// PR mode only: the reviewer marked the PR description reviewed, which
    /// collapses it to its title row. Older sessions without this field
    /// deserialize as `false`.
    #[serde(default)]
    pub pr_description_reviewed: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub review_comments: Vec<Comment>,
    #[serde(with = "path_codec::map")]
    pub files: HashMap<PathBuf, FileReview>,
    pub session_notes: Option<String>,
}

impl ReviewSession {
    fn file_review_is_invalidated(review: &FileReview, content_hash: u64) -> bool {
        review.reviewed && review.content_hash != Some(content_hash)
    }

    pub fn new(
        repo_path: PathBuf,
        base_commit: String,
        branch_name: Option<String>,
        diff_source: SessionDiffSource,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            version: "1.3".to_string(),
            repo_path,
            branch_name,
            base_commit,
            diff_source,
            commit_range: None,
            pr_session_key: None,
            remote_comments_visibility: PrCommentsVisibility::default(),
            commit_selection_range: None,
            revision_spec: None,
            pr_description_reviewed: false,
            created_at: now,
            updated_at: now,
            review_comments: Vec::new(),
            files: HashMap::new(),
            session_notes: None,
        }
    }

    pub fn reviewed_count(&self) -> usize {
        self.files.values().filter(|f| f.reviewed).count()
    }

    pub fn has_reviewed_state(&self) -> bool {
        self.pr_description_reviewed
            || self.files.values().any(|file| {
                file.reviewed || !file.reviewed_diffs.is_empty() || !file.reviewed_hunks.is_empty()
            })
    }

    /// Registers a file in the session. Returns true if the file was previously
    /// reviewed but its content changed, causing reviewed status to be reset.
    pub fn add_file(&mut self, path: PathBuf, status: FileStatus, content_hash: u64) -> bool {
        if let Some(review) = self.files.get_mut(&path) {
            let invalidated = Self::file_review_is_invalidated(review, content_hash);
            review.content_hash = Some(content_hash);
            review.reviewed = review.reviewed_diffs.contains(&content_hash);
            return invalidated;
        }
        self.files
            .insert(path.clone(), FileReview::new(path, status, content_hash));
        false
    }

    pub fn add_diff_file(&mut self, file: &DiffFile) -> bool {
        let path = file.display_path().clone();
        let invalidated = self.add_file(path.clone(), file.status, file.content_hash);
        // No marks means nothing to prune, so skip hashing the file's hunks.
        if let Some(review) = self.files.get_mut(&path)
            && !review.reviewed_hunks.is_empty()
        {
            let valid_hunks: BTreeSet<_> = file.hunk_review_keys().into_iter().collect();
            review
                .reviewed_hunks
                .retain(|key| valid_hunks.contains(key));
        }
        invalidated
    }

    pub(crate) fn reconcile_diff_files(&mut self, diff_files: &[DiffFile]) {
        for file in diff_files {
            self.add_diff_file(file);
        }
    }

    pub(crate) fn invalidated_diff_file_count(&self, diff_files: &[DiffFile]) -> usize {
        diff_files
            .iter()
            .filter(|file| {
                self.files.get(file.display_path()).is_some_and(|review| {
                    Self::file_review_is_invalidated(review, file.content_hash)
                })
            })
            .count()
    }

    /// Register a transient filtered diff without dropping hunk keys that
    /// belong to the broader persisted review scope.
    /// A subset hash must not overwrite the persisted one, so an existing
    /// file keeps its `reviewed` flag, `content_hash` and hunk marks.
    pub fn add_diff_file_preserving_hunks(&mut self, file: &DiffFile) -> bool {
        let path = file.display_path().clone();
        if !self.files.contains_key(&path) {
            self.add_file(path, file.status, file.content_hash);
        }
        false
    }

    pub fn get_file_mut(&mut self, path: &PathBuf) -> Option<&mut FileReview> {
        self.files.get_mut(path)
    }

    pub(crate) fn remove_comment(&mut self, location: &CommentLocation) -> bool {
        match location {
            CommentLocation::Review { index } => {
                if self
                    .review_comments
                    .get(*index)
                    .is_some_and(|comment| !comment.is_locked())
                {
                    self.review_comments.remove(*index);
                    return true;
                }
            }
            CommentLocation::File { path, index } => {
                if let Some(review) = self.get_file_mut(path)
                    && review
                        .file_comments
                        .get(*index)
                        .is_some_and(|comment| !comment.is_locked())
                {
                    review.file_comments.remove(*index);
                    return true;
                }
            }
            CommentLocation::Line {
                path,
                line,
                side,
                index,
            } => {
                if let Some(review) = self.get_file_mut(path)
                    && let Some(comments) = review.line_comments.get_mut(line)
                    && comments.get(*index).is_some_and(|comment| {
                        !comment.is_locked() && comment.side.unwrap_or(LineSide::New) == *side
                    })
                {
                    comments.remove(*index);
                    if comments.is_empty() {
                        review.line_comments.remove(line);
                    }
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn find_comment_by_id(&self, comment_id: &str) -> Option<CommentLocation> {
        for (index, comment) in self.review_comments.iter().enumerate() {
            if comment.id == comment_id {
                return Some(CommentLocation::Review { index });
            }
        }
        for (path, review) in &self.files {
            for (index, comment) in review.file_comments.iter().enumerate() {
                if comment.id == comment_id {
                    return Some(CommentLocation::File {
                        path: path.clone(),
                        index,
                    });
                }
            }
            for (line, comments) in &review.line_comments {
                for (index, comment) in comments.iter().enumerate() {
                    if comment.id == comment_id {
                        return Some(CommentLocation::Line {
                            path: path.clone(),
                            line: *line,
                            side: comment.side.unwrap_or(LineSide::New),
                            index,
                        });
                    }
                }
            }
        }
        None
    }

    pub fn has_comments(&self) -> bool {
        !self.review_comments.is_empty() || self.files.values().any(|f| f.comment_count() > 0)
    }

    pub fn comment_count(&self) -> usize {
        self.review_comments.len()
            + self
                .files
                .values()
                .map(|f| f.comment_count())
                .sum::<usize>()
    }

    pub fn clear_comments(&mut self, scope: ClearScope) -> (usize, usize) {
        let mut cleared = self.review_comments.len();
        let mut unreviewed = 0;
        self.review_comments.retain(Comment::is_locked);
        cleared -= self.review_comments.len();
        for file in self.files.values_mut() {
            let comments_before = file.comment_count();
            file.file_comments.retain(Comment::is_locked);
            file.line_comments.retain(|_, comments| {
                comments.retain(Comment::is_locked);
                !comments.is_empty()
            });
            cleared += comments_before - file.comment_count();
            if scope == ClearScope::CommentsAndReviewed {
                if file.reviewed
                    || !file.reviewed_diffs.is_empty()
                    || !file.reviewed_hunks.is_empty()
                {
                    unreviewed += 1;
                }
                file.reviewed = false;
                file.reviewed_diffs.clear();
                file.reviewed_diff_hunks.clear();
                file.reviewed_hunks.clear();
            }
        }
        // The PR description's mark is reset too, but it is not a file, so it
        // stays out of the unreviewed-files count.
        if scope == ClearScope::CommentsAndReviewed {
            self.pr_description_reviewed = false;
        }
        (cleared, unreviewed)
    }

    /// Drop every comment and review mark, including forge-locked comments and
    /// session notes. Used when the saved review was deleted: its in-memory
    /// copy must not write anything back on the next save.
    pub(crate) fn clear_for_deleted_review(&mut self) {
        self.review_comments.clear();
        for file in self.files.values_mut() {
            file.file_comments.clear();
            file.line_comments.clear();
            file.reviewed = false;
            file.reviewed_diffs.clear();
            file.reviewed_diff_hunks.clear();
            file.reviewed_hunks.clear();
        }
        self.pr_description_reviewed = false;
        self.session_notes = None;
    }

    pub fn is_file_reviewed(&self, path: &PathBuf) -> bool {
        self.files.get(path).map(|r| r.reviewed).unwrap_or(false)
    }

    pub fn is_diff_reviewed(&self, file: &DiffFile) -> bool {
        self.files
            .get(file.display_path())
            .is_some_and(|review| review.is_diff_reviewed(file.content_hash))
    }

    pub fn is_hunk_reviewed(&self, path: &PathBuf, key: &str) -> bool {
        self.files
            .get(path)
            .is_some_and(|review| review.reviewed_hunks.contains(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::comment::{Comment, CommentLifecycleState, CommentType};
    use crate::model::{DiffHunk, DiffLine, LineOrigin};

    // Arbitrary hash value for tests that don't care about the specific hash.
    const SOME_HASH: u64 = 0xdeadbeef;

    fn test_session() -> ReviewSession {
        ReviewSession::new(
            PathBuf::from("/repo"),
            "abc123".to_string(),
            None,
            SessionDiffSource::WorkingTree,
        )
    }

    fn test_hunk(new_start: u32, content: &str) -> DiffHunk {
        DiffHunk {
            header: format!("@@ -{new_start},1 +{new_start},1 @@"),
            lines: vec![DiffLine {
                origin: LineOrigin::Context,
                content: content.to_string(),
                old_lineno: Some(new_start),
                new_lineno: Some(new_start),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: new_start,
            old_count: 1,
            new_start,
            new_count: 1,
        }
    }

    fn test_diff_file(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: None,
            new_path: Some(PathBuf::from(path)),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    #[test]
    fn should_return_zero_when_clearing_empty_session() {
        let mut session = test_session();
        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsAndReviewed);
        assert_eq!(cleared, 0);
        assert_eq!(unreviewed, 0);
    }

    #[test]
    fn should_record_whole_diff_coverage_without_creating_explicit_hunk_marks() {
        let file = test_diff_file(
            "a.rs",
            vec![test_hunk(10, "first"), test_hunk(40, "second")],
        );
        let mut session = test_session();
        session.add_diff_file(&file);
        let review = session.get_file_mut(file.display_path()).unwrap();

        assert!(review.mark_diff_reviewed(&file));
        assert!(!review.mark_diff_reviewed(&file));
        assert!(review.is_reviewed());
        assert!(review.reviewed_hunks.is_empty());
        assert_eq!(
            review.reviewed_diff_hunks[&file.content_hash],
            file.hunk_review_keys().into_iter().collect()
        );

        let restored: ReviewSession =
            serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!(
            restored.files[file.display_path()].reviewed_diff_hunks,
            session.files[file.display_path()].reviewed_diff_hunks
        );
    }

    #[test]
    fn should_keep_explicit_hunk_marks_when_unmarking_whole_diff_coverage() {
        let file = test_diff_file("a.rs", vec![test_hunk(10, "first")]);
        let mut review =
            FileReview::new(file.display_path().clone(), file.status, file.content_hash);
        let key = file.hunk_review_keys()[0].clone();
        review.toggle_hunk_reviewed(key.clone());
        review.mark_diff_reviewed(&file);

        assert!(!review.toggle_diff_reviewed(file.content_hash));
        assert!(review.reviewed_diff_hunks.is_empty());
        assert!(review.reviewed_hunks.contains(&key));
        assert!(!review.is_reviewed());
    }

    #[test]
    fn should_preserve_other_selections_coverage_and_parent_hash() {
        let whole = test_diff_file(
            "a.rs",
            vec![test_hunk(10, "first"), test_hunk(40, "second")],
        );
        let subset = test_diff_file("a.rs", vec![test_hunk(10, "first")]);
        let mut session = test_session();
        session.add_diff_file(&whole);
        session
            .get_file_mut(whole.display_path())
            .unwrap()
            .mark_diff_reviewed(&subset);
        let review = &session.files[whole.display_path()];
        assert_eq!(review.content_hash, Some(whole.content_hash));
        assert!(!review.is_reviewed());
        assert!(review.is_diff_reviewed(subset.content_hash));
        assert_eq!(review.reviewed_diff_hunks.len(), 1);

        session.add_diff_file(&whole);
        assert!(
            session.files[whole.display_path()]
                .reviewed_diff_hunks
                .contains_key(&subset.content_hash)
        );
        session.clear_comments(ClearScope::CommentsOnly);
        assert!(
            !session.files[whole.display_path()]
                .reviewed_diff_hunks
                .is_empty()
        );
        session.clear_comments(ClearScope::CommentsAndReviewed);
        assert!(
            session.files[whole.display_path()]
                .reviewed_diff_hunks
                .is_empty()
        );
    }

    #[test]
    fn should_load_legacy_file_marks_without_inventing_hunk_coverage() {
        let mut session = test_session();
        let file = test_diff_file("a.rs", vec![test_hunk(10, "first")]);
        session.add_diff_file(&file);
        session
            .get_file_mut(file.display_path())
            .unwrap()
            .mark_reviewed();
        let mut json = serde_json::to_value(&session).unwrap();
        let stored = json["files"]["a.rs"].as_object_mut().unwrap();
        stored.remove("reviewed_diff_hunks");
        stored.remove("reviewed_diffs");
        let restored: ReviewSession = serde_json::from_value(json).unwrap();
        let review = &restored.files[file.display_path()];
        assert!(review.is_diff_reviewed(file.content_hash));
        assert!(review.reviewed_diff_hunks.is_empty());
    }

    #[test]
    fn should_clear_review_level_comments() {
        let mut session = test_session();
        session.review_comments.push(Comment::new(
            "note".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        session.review_comments.push(Comment::new(
            "issue".to_string(),
            CommentType::from_id("issue"),
            None,
        ));

        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsAndReviewed);
        assert_eq!(cleared, 2);
        assert_eq!(unreviewed, 0);
        assert!(session.review_comments.is_empty());
    }

    #[test]
    fn should_clear_file_and_line_comments() {
        let mut session = test_session();
        let path = PathBuf::from("src/main.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        let file = session.get_file_mut(&path).unwrap();
        file.add_file_comment(Comment::new(
            "comment".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        file.add_line_comment(
            10,
            Comment::new("line".to_string(), CommentType::from_id("note"), None),
        );

        let (cleared, _) = session.clear_comments(ClearScope::CommentsAndReviewed);
        assert_eq!(cleared, 2);

        let file = session.files.get(&path).unwrap();
        assert!(file.file_comments.is_empty());
        assert!(file.line_comments.is_empty());
    }

    #[test]
    fn should_preserve_locked_comments_when_clearing() {
        let mut session = test_session();
        let path = PathBuf::from("src/main.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);

        let mut pushed = Comment::new(
            "pushed review".to_string(),
            CommentType::from_id("note"),
            None,
        );
        pushed.lifecycle_state = CommentLifecycleState::PushedDraft;
        session.review_comments.push(pushed);
        session.review_comments.push(Comment::new(
            "local review".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        let mut submitted = Comment::new(
            "submitted file".to_string(),
            CommentType::from_id("note"),
            None,
        );
        submitted.lifecycle_state = CommentLifecycleState::Submitted;
        let file = session.get_file_mut(&path).unwrap();
        file.add_file_comment(submitted);
        file.add_file_comment(Comment::new(
            "local file".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        let mut pushed_line = Comment::new(
            "pushed line".to_string(),
            CommentType::from_id("note"),
            Some(LineSide::New),
        );
        pushed_line.lifecycle_state = CommentLifecycleState::PushedDraft;
        file.add_line_comment(10, pushed_line);
        file.add_line_comment(
            10,
            Comment::new(
                "local line".to_string(),
                CommentType::from_id("note"),
                Some(LineSide::New),
            ),
        );

        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsOnly);

        assert_eq!((cleared, unreviewed), (3, 0));
        assert_eq!(session.comment_count(), 3);
        assert_eq!(session.review_comments[0].content, "pushed review");
        let file = session.files.get(&path).unwrap();
        assert_eq!(file.file_comments[0].content, "submitted file");
        assert_eq!(file.line_comments[&10][0].content, "pushed line");
    }

    #[test]
    fn should_clear_locked_comments_and_marks_when_deleting_a_review() {
        let mut session = test_session();
        let path = PathBuf::from("src/main.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        let mut pushed = Comment::new(
            "pushed review".to_string(),
            CommentType::from_id("note"),
            None,
        );
        pushed.lifecycle_state = CommentLifecycleState::PushedDraft;
        session.review_comments.push(pushed);
        let mut submitted = Comment::new(
            "submitted file".to_string(),
            CommentType::from_id("note"),
            None,
        );
        submitted.lifecycle_state = CommentLifecycleState::Submitted;
        let file = session.get_file_mut(&path).unwrap();
        file.add_file_comment(submitted);
        let mut line = Comment::new(
            "pending line".to_string(),
            CommentType::from_id("note"),
            Some(LineSide::New),
        );
        line.lifecycle_state = CommentLifecycleState::PushedDraft;
        file.add_line_comment(10, line);
        file.toggle_diff_reviewed(SOME_HASH);
        file.reviewed_hunks.insert("hunk".to_string());
        session.pr_description_reviewed = true;
        session.session_notes = Some("notes".to_string());

        session.clear_for_deleted_review();

        assert_eq!(session.comment_count(), 0);
        assert!(!session.has_reviewed_state());
        assert!(session.session_notes.is_none());
    }

    #[test]
    fn should_find_review_level_comment_by_id() {
        let mut session = test_session();
        let first = Comment::new("first".to_string(), CommentType::from_id("note"), None);
        let second = Comment::new("second".to_string(), CommentType::from_id("note"), None);
        let second_id = second.id.clone();
        session.review_comments.push(first);
        session.review_comments.push(second);

        let location = session.find_comment_by_id(&second_id);

        assert!(matches!(
            location,
            Some(CommentLocation::Review { index: 1 })
        ));
    }

    #[test]
    fn should_find_file_level_comment_by_id() {
        let mut session = test_session();
        let path = PathBuf::from("src/main.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        let comment = Comment::new("note".to_string(), CommentType::from_id("note"), None);
        let comment_id = comment.id.clone();
        let file = session.get_file_mut(&path).unwrap();
        file.add_file_comment(comment);

        let location = session.find_comment_by_id(&comment_id).unwrap();

        let CommentLocation::File {
            path: found_path,
            index,
        } = location
        else {
            panic!("expected file-level comment location");
        };
        assert_eq!(found_path, path);
        assert_eq!(index, 0);
    }

    #[test]
    fn should_find_line_level_comment_by_id_with_side() {
        let mut session = test_session();
        let path = PathBuf::from("src/main.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        let comment = Comment::new(
            "note".to_string(),
            CommentType::from_id("note"),
            Some(LineSide::Old),
        );
        let comment_id = comment.id.clone();
        let file = session.get_file_mut(&path).unwrap();
        file.add_line_comment(42, comment);

        let location = session.find_comment_by_id(&comment_id).unwrap();

        let CommentLocation::Line {
            path: found_path,
            line,
            side,
            index,
        } = location
        else {
            panic!("expected line-level comment location");
        };
        assert_eq!(found_path, path);
        assert_eq!(line, 42);
        assert_eq!(side, LineSide::Old);
        assert_eq!(index, 0);
    }

    #[test]
    fn should_return_none_for_unknown_comment_id() {
        let mut session = test_session();
        session.review_comments.push(Comment::new(
            "note".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        assert!(session.find_comment_by_id("no-such-id").is_none());
    }

    #[test]
    fn should_count_review_level_and_file_and_line_comments() {
        let mut session = test_session();
        assert_eq!(session.comment_count(), 0);

        session.review_comments.push(Comment::new(
            "note".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        let path = PathBuf::from("src/main.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        let file = session.get_file_mut(&path).unwrap();
        file.add_file_comment(Comment::new(
            "comment".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        file.add_line_comment(
            10,
            Comment::new("line".to_string(), CommentType::from_id("note"), None),
        );

        assert_eq!(session.comment_count(), 3);
    }

    #[test]
    fn should_reset_reviewed_status_on_all_files() {
        let mut session = test_session();
        let path_a = PathBuf::from("a.rs");
        let path_b = PathBuf::from("b.rs");
        session.add_file(path_a.clone(), FileStatus::Modified, SOME_HASH);
        session.add_file(path_b.clone(), FileStatus::Added, SOME_HASH);

        session.get_file_mut(&path_a).unwrap().mark_reviewed();
        session.get_file_mut(&path_b).unwrap().mark_reviewed();

        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsAndReviewed);
        assert_eq!(cleared, 0);
        assert_eq!(unreviewed, 2);
        assert!(!session.is_file_reviewed(&path_a));
        assert!(!session.is_file_reviewed(&path_b));
        assert!(!session.files[&path_a].is_diff_reviewed(SOME_HASH));
        assert!(!session.files[&path_b].is_diff_reviewed(SOME_HASH));
    }

    #[test]
    fn should_only_count_reviewed_files_as_unreviewed() {
        let mut session = test_session();
        let reviewed = PathBuf::from("reviewed.rs");
        let pending = PathBuf::from("pending.rs");
        session.add_file(reviewed.clone(), FileStatus::Modified, SOME_HASH);
        session.add_file(pending.clone(), FileStatus::Modified, SOME_HASH);

        session.get_file_mut(&reviewed).unwrap().mark_reviewed();

        let (_, unreviewed) = session.clear_comments(ClearScope::CommentsAndReviewed);
        assert_eq!(unreviewed, 1);
    }

    #[test]
    fn should_clear_both_comments_and_reviewed_status() {
        let mut session = test_session();
        let path = PathBuf::from("src/lib.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        let file = session.get_file_mut(&path).unwrap();
        file.mark_reviewed();
        file.add_file_comment(Comment::new(
            "comment".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        session.review_comments.push(Comment::new(
            "review".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsAndReviewed);
        assert_eq!(cleared, 2);
        assert_eq!(unreviewed, 1);
        assert!(!session.is_file_reviewed(&path));
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        assert!(!session.is_file_reviewed(&path));
    }

    #[test]
    fn should_clear_hunk_reviewed_status() {
        let mut session = test_session();
        let file = test_diff_file("src/main.rs", vec![test_hunk(10, "same")]);
        let path = file.display_path().clone();
        let key = file.hunk_review_key(0).unwrap();

        session.add_diff_file(&file);
        session
            .get_file_mut(&path)
            .unwrap()
            .toggle_hunk_reviewed(key.clone());

        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsAndReviewed);

        assert_eq!(cleared, 0);
        assert_eq!(unreviewed, 1);
        assert!(!session.is_hunk_reviewed(&path, &key));
    }

    #[test]
    fn should_preserve_reviewed_status_when_requested() {
        let mut session = test_session();
        let path = PathBuf::from("src/lib.rs");
        session.add_file(path.clone(), FileStatus::Modified, SOME_HASH);
        let file = session.get_file_mut(&path).unwrap();
        file.mark_reviewed();
        file.add_file_comment(Comment::new(
            "comment".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        session.review_comments.push(Comment::new(
            "review".to_string(),
            CommentType::from_id("note"),
            None,
        ));

        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsOnly);
        assert_eq!(cleared, 2);
        assert_eq!(unreviewed, 0);
        assert!(session.is_file_reviewed(&path));
    }

    #[test]
    fn should_store_content_hash_on_new_file() {
        let mut session = test_session();
        let path = PathBuf::from("new.rs");
        session.add_file(path.clone(), FileStatus::Added, 42);

        let file = session.files.get(&path).unwrap();
        assert_eq!(file.content_hash, Some(42));
        assert!(!file.reviewed);
    }

    #[test]
    fn should_scope_a_diff_mark_to_its_content_hash() {
        let mut session = test_session();
        let path = PathBuf::from("scoped.rs");
        session.add_file(path.clone(), FileStatus::Modified, 100);

        let review = session.get_file_mut(&path).unwrap();
        assert!(review.toggle_diff_reviewed(200));

        assert!(review.is_diff_reviewed(200));
        assert!(!review.is_diff_reviewed(100));
        assert!(!session.is_file_reviewed(&path));
    }

    #[test]
    fn should_mark_the_whole_review_when_marking_its_own_diff() {
        let mut session = test_session();
        let path = PathBuf::from("whole.rs");
        session.add_file(path.clone(), FileStatus::Modified, 100);

        session
            .get_file_mut(&path)
            .unwrap()
            .toggle_diff_reviewed(100);
        assert!(session.is_file_reviewed(&path));
        assert_eq!(session.reviewed_count(), 1);

        session
            .get_file_mut(&path)
            .unwrap()
            .toggle_diff_reviewed(100);
        assert!(!session.is_file_reviewed(&path));
    }

    #[test]
    fn should_read_a_legacy_reviewed_flag_as_a_mark_on_its_hash() {
        let json = r#"{
            "path": "legacy.rs",
            "reviewed": true,
            "status": "modified",
            "file_comments": [],
            "line_comments": {},
            "content_hash": 100
        }"#;
        let mut review: FileReview = serde_json::from_str(json).unwrap();

        assert!(review.is_diff_reviewed(100));
        assert!(!review.is_diff_reviewed(200));
        assert!(!review.toggle_diff_reviewed(100));
        assert!(!review.reviewed);
        assert!(review.reviewed_diffs.is_empty());
    }

    #[test]
    fn should_load_a_file_whose_marks_hold_its_hash_as_reviewed() {
        let json = r#"{
            "path": "out_of_step.rs",
            "reviewed": false,
            "status": "modified",
            "file_comments": [],
            "line_comments": {},
            "content_hash": 100,
            "reviewed_diffs": [100]
        }"#;
        let review: FileReview = serde_json::from_str(json).unwrap();

        assert!(review.reviewed);
    }

    #[test]
    fn should_restore_the_whole_review_mark_when_its_diff_comes_back() {
        let mut session = test_session();
        let path = PathBuf::from("reverted.rs");
        session.add_file(path.clone(), FileStatus::Modified, 100);
        session
            .get_file_mut(&path)
            .unwrap()
            .toggle_diff_reviewed(100);

        assert!(session.add_file(path.clone(), FileStatus::Modified, 200));
        assert!(!session.is_file_reviewed(&path));
        session.add_file(path.clone(), FileStatus::Modified, 100);

        assert!(session.is_file_reviewed(&path));
    }

    #[test]
    fn add_file_hash_transitions() {
        // (label, path, first_hash, mark_first, second_hash, expect_invalidated, expect_reviewed_after)
        for (label, path_str, hash1, mark, hash2, expect_invalidated, expect_reviewed) in [
            (
                "keep_reviewed_when_hash_unchanged",
                "stable.rs",
                100u64,
                true,
                100u64,
                false,
                true,
            ),
            (
                "reset_reviewed_when_hash_changes",
                "changed.rs",
                100,
                true,
                200,
                true,
                false,
            ),
            (
                "unreviewed_file_with_changed_hash_not_invalidated",
                "pending.rs",
                100,
                false,
                200,
                false,
                false,
            ),
            (
                "update_hash_even_when_not_reviewed",
                "evolving.rs",
                100,
                false,
                200,
                false,
                false,
            ),
        ] {
            let mut session = test_session();
            let path = PathBuf::from(path_str);
            session.add_file(path.clone(), FileStatus::Modified, hash1);
            if mark {
                session.get_file_mut(&path).unwrap().mark_reviewed();
            }

            let invalidated = session.add_file(path.clone(), FileStatus::Modified, hash2);
            assert_eq!(invalidated, expect_invalidated, "{label}: invalidated");
            assert_eq!(
                session.is_file_reviewed(&path),
                expect_reviewed,
                "{label}: reviewed"
            );
            let file = session.files.get(&path).unwrap();
            assert_eq!(file.content_hash, Some(hash2), "{label}: stored hash");
        }
    }

    /// Snapshot of a session JSON produced before PR 3 landed. New fields
    /// must deserialize with defaults; this guards against accidental
    /// breaking changes to the on-disk format.
    const LEGACY_SESSION_JSON: &str = r##"{
        "id": "abc-uuid",
        "version": "1.2",
        "repo_path": "/tmp/test-repo",
        "branch_name": "main",
        "base_commit": "deadbeef",
        "diff_source": "working_tree",
        "created_at": "2026-05-01T12:00:00Z",
        "updated_at": "2026-05-01T12:00:00Z",
        "review_comments": [],
        "files": {},
        "session_notes": null
    }"##;

    #[test]
    fn should_deserialize_pre_pr3_session_without_breakage() {
        // given a session JSON from before PR 3 landed
        // when
        let session: ReviewSession =
            serde_json::from_str(LEGACY_SESSION_JSON).expect("legacy session should parse");
        // then — new fields default to None / their default and identity is preserved
        assert_eq!(session.id, "abc-uuid");
        assert_eq!(session.base_commit, "deadbeef");
        assert_eq!(session.diff_source, SessionDiffSource::WorkingTree);
        assert!(session.pr_session_key.is_none());
        assert!(session.commit_range.is_none());
        // Per spec: an older session without remote_comments_visibility
        // defaults to `Unresolved` on read so PR-mode behavior stays sane.
        assert_eq!(
            session.remote_comments_visibility,
            PrCommentsVisibility::Unresolved
        );
    }

    #[test]
    fn should_round_trip_remote_comments_visibility_on_session() {
        // given
        let mut session = ReviewSession::new(
            PathBuf::from("forge:github.com/agavra/tuicr"),
            "abcdef0123456789".to_string(),
            Some("reviews".to_string()),
            SessionDiffSource::PullRequest,
        );
        session.remote_comments_visibility = PrCommentsVisibility::All;
        // when
        let json = serde_json::to_string(&session).unwrap();
        let restored: ReviewSession = serde_json::from_str(&json).unwrap();
        // then
        assert_eq!(
            restored.remote_comments_visibility,
            PrCommentsVisibility::All
        );
    }

    #[test]
    fn should_round_trip_commit_selection_range_on_pr_session() {
        // given a PR session with a strict-subset commit range selection
        let mut session = ReviewSession::new(
            PathBuf::from("forge:github.com/agavra/tuicr"),
            "abcdef0123456789".to_string(),
            Some("reviews".to_string()),
            SessionDiffSource::PullRequest,
        );
        session.commit_selection_range = Some((1, 3));
        // when
        let json = serde_json::to_string(&session).unwrap();
        let restored: ReviewSession = serde_json::from_str(&json).unwrap();
        // then
        assert_eq!(restored.commit_selection_range, Some((1, 3)));
    }

    #[test]
    fn should_round_trip_comment_commit_id_on_session() {
        // given a session with a file comment and a line comment both scoped
        // to a single commit
        use crate::model::comment::LineSide;
        let mut session = test_session();
        session.add_file(PathBuf::from("src/lib.rs"), FileStatus::Modified, SOME_HASH);
        let file_comment = Comment::new(
            "file note on commit aaa".to_string(),
            CommentType::from_id("note"),
            None,
        )
        .with_commit_id("aaa111");
        let line_comment = Comment::new(
            "line note on commit bbb".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        )
        .with_commit_id("bbb222");
        let review = session.get_file_mut(&PathBuf::from("src/lib.rs")).unwrap();
        review.add_file_comment(file_comment.clone());
        review.add_line_comment(42, line_comment.clone());

        // when serialized and restored
        let json = serde_json::to_string(&session).unwrap();
        let restored: ReviewSession = serde_json::from_str(&json).unwrap();

        // then the commit_id survives the round trip
        let r = restored.files.get(&PathBuf::from("src/lib.rs")).unwrap();
        assert_eq!(r.file_comments.len(), 1);
        assert_eq!(
            r.file_comments[0].commit_id,
            Some("aaa111".to_string()),
            "file comment commit_id must round-trip"
        );
        let line = r.line_comments.get(&42).unwrap();
        assert_eq!(line.len(), 1);
        assert_eq!(
            line[0].commit_id,
            Some("bbb222".to_string()),
            "line comment commit_id must round-trip"
        );
    }

    #[test]
    fn should_default_commit_id_to_none_for_legacy_comment_json() {
        // given a comment JSON saved before commit_id existed
        let json = r#"{
            "id": "legacy-id",
            "content": "old note",
            "comment_type": "note",
            "created_at": "2024-01-01T00:00:00Z",
            "line_context": null,
            "side": null,
            "line_range": null,
            "author": "user",
            "lifecycle_state": "local_draft",
            "remote_review_id": null,
            "remote_comment_id": null
        }"#;
        // when
        let comment: Comment = serde_json::from_str(json).unwrap();
        // then
        assert_eq!(
            comment.commit_id, None,
            "comment JSON without commit_id must default to None"
        );
    }

    #[test]
    fn should_default_added_fields_to_sensible_values_for_legacy_session() {
        // Guards both pr_description_reviewed (added in PR 3 era) and
        // commit_selection_range: a legacy session JSON parses and each new
        // field takes its documented default.
        let session: ReviewSession =
            serde_json::from_str(LEGACY_SESSION_JSON).expect("legacy session should parse");
        assert!(!session.pr_description_reviewed);
        assert_eq!(session.commit_selection_range, None);
    }

    #[test]
    fn should_round_trip_pr_description_reviewed_on_pr_session() {
        // given
        let mut session = ReviewSession::new(
            PathBuf::from("forge:github.com/agavra/tuicr"),
            "abcdef0123456789".to_string(),
            Some("reviews".to_string()),
            SessionDiffSource::PullRequest,
        );
        session.pr_description_reviewed = true;
        // when
        let json = serde_json::to_string(&session).unwrap();
        let restored: ReviewSession = serde_json::from_str(&json).unwrap();
        // then
        assert!(restored.pr_description_reviewed);
        assert!(restored.has_reviewed_state());
    }

    #[test]
    fn should_clear_pr_description_reviewed_only_with_reviewed_marks() {
        let mut session = ReviewSession::new(
            PathBuf::from("forge:github.com/agavra/tuicr"),
            "abcdef0123456789".to_string(),
            None,
            SessionDiffSource::PullRequest,
        );
        session.pr_description_reviewed = true;

        session.clear_comments(ClearScope::CommentsOnly);
        assert!(session.pr_description_reviewed);

        let (cleared, unreviewed) = session.clear_comments(ClearScope::CommentsAndReviewed);
        assert_eq!(
            (cleared, unreviewed),
            (0, 0),
            "the description is not a file"
        );
        assert!(!session.pr_description_reviewed);
    }

    #[test]
    fn should_round_trip_pr_session_via_serde() {
        // given
        let mut session = ReviewSession::new(
            PathBuf::from("forge:github.com/agavra/tuicr"),
            "abcdef0123456789".to_string(),
            Some("reviews".to_string()),
            SessionDiffSource::PullRequest,
        );
        let key = PrSessionKey::new(
            crate::forge::traits::ForgeRepository::github("github.com", "agavra", "tuicr"),
            125,
            "abcdef0123456789".to_string(),
        );
        session.pr_session_key = Some(key.clone());
        // when
        let json = serde_json::to_string(&session).unwrap();
        let restored: ReviewSession = serde_json::from_str(&json).unwrap();
        // then
        assert_eq!(restored.pr_session_key, Some(key));
        assert_eq!(restored.diff_source, SessionDiffSource::PullRequest);
    }

    #[test]
    fn should_default_reviewed_hunks_for_legacy_file_review() {
        let json = r#"{
            "path": "src/main.rs",
            "reviewed": false,
            "status": "modified",
            "file_comments": [],
            "line_comments": {},
            "content_hash": 123
        }"#;

        let review: FileReview = serde_json::from_str(json).unwrap();
        assert!(review.reviewed_hunks.is_empty());
    }

    #[test]
    fn should_roundtrip_reviewed_hunks() {
        let mut session = test_session();
        let file = test_diff_file("src/main.rs", vec![test_hunk(10, "same")]);
        let path = file.display_path().clone();
        let key = file.hunk_review_key(0).unwrap();

        session.add_diff_file(&file);
        session
            .get_file_mut(&path)
            .unwrap()
            .toggle_hunk_reviewed(key.clone());

        let json = serde_json::to_string(&session).unwrap();
        let loaded: ReviewSession = serde_json::from_str(&json).unwrap();
        assert!(loaded.is_hunk_reviewed(&path, &key));
    }

    #[test]
    fn should_preserve_reviewed_hunk_when_only_line_numbers_shift() {
        let mut session = test_session();
        let original = test_diff_file("src/main.rs", vec![test_hunk(10, "same")]);
        let path = original.display_path().clone();
        let key = original.hunk_review_key(0).unwrap();

        session.add_diff_file(&original);
        session
            .get_file_mut(&path)
            .unwrap()
            .toggle_hunk_reviewed(key.clone());

        let shifted = test_diff_file("src/main.rs", vec![test_hunk(30, "same")]);
        let shifted_key = shifted.hunk_review_key(0).unwrap();
        session.add_diff_file(&shifted);

        assert_eq!(key, shifted_key);
        assert!(session.is_hunk_reviewed(&path, &shifted_key));
    }

    #[test]
    fn should_use_line_aware_keys_for_repeated_identical_hunks() {
        let mut session = test_session();
        let original = test_diff_file(
            "src/main.rs",
            vec![test_hunk(10, "same"), test_hunk(20, "same")],
        );
        let path = original.display_path().clone();
        let first_key = original.hunk_review_key(0).unwrap();
        let second_key = original.hunk_review_key(1).unwrap();

        session.add_diff_file(&original);
        session
            .get_file_mut(&path)
            .unwrap()
            .toggle_hunk_reviewed(first_key.clone());

        let shifted = test_diff_file(
            "src/main.rs",
            vec![test_hunk(30, "same"), test_hunk(40, "same")],
        );
        session.add_diff_file(&shifted);

        assert_ne!(first_key, second_key);
        assert_ne!(first_key, shifted.hunk_review_key(0).unwrap());
        assert_ne!(second_key, shifted.hunk_review_key(1).unwrap());
        assert!(!session.is_hunk_reviewed(&path, &first_key));
        assert!(!session.is_hunk_reviewed(&path, &second_key));
    }

    #[test]
    fn should_not_move_reviewed_status_between_identical_hunks() {
        let mut session = test_session();
        let original = test_diff_file(
            "src/main.rs",
            vec![
                test_hunk(10, "same"),
                test_hunk(20, "same"),
                test_hunk(30, "same"),
            ],
        );
        let path = original.display_path().clone();
        let first_key = original.hunk_review_key(0).unwrap();
        let second_key = original.hunk_review_key(1).unwrap();
        let third_key = original.hunk_review_key(2).unwrap();

        session.add_diff_file(&original);
        let review = session.get_file_mut(&path).unwrap();
        review.toggle_hunk_reviewed(first_key.clone());
        review.toggle_hunk_reviewed(second_key.clone());

        let updated = test_diff_file(
            "src/main.rs",
            vec![
                test_hunk(10, "same"),
                test_hunk(20, "changed"),
                test_hunk(30, "same"),
            ],
        );
        let updated_first_key = updated.hunk_review_key(0).unwrap();
        let updated_third_key = updated.hunk_review_key(2).unwrap();
        session.add_diff_file(&updated);

        assert_eq!(first_key, updated_first_key);
        assert_eq!(third_key, updated_third_key);
        assert!(session.is_hunk_reviewed(&path, &updated_first_key));
        assert!(!session.is_hunk_reviewed(&path, &updated.hunk_review_key(1).unwrap()));
        assert!(!session.is_hunk_reviewed(&path, &updated_third_key));
    }

    #[test]
    fn should_prune_reviewed_hunks_that_no_longer_exist() {
        let mut session = test_session();
        let original = test_diff_file(
            "src/main.rs",
            vec![test_hunk(10, "kept"), test_hunk(20, "removed")],
        );
        let path = original.display_path().clone();
        let kept_key = original.hunk_review_key(0).unwrap();
        let removed_key = original.hunk_review_key(1).unwrap();

        session.add_diff_file(&original);
        let review = session.get_file_mut(&path).unwrap();
        review.toggle_hunk_reviewed(kept_key.clone());
        review.toggle_hunk_reviewed(removed_key.clone());

        let updated = test_diff_file(
            "src/main.rs",
            vec![test_hunk(10, "kept"), test_hunk(30, "new")],
        );
        session.add_diff_file(&updated);

        assert!(session.is_hunk_reviewed(&path, &kept_key));
        assert!(!session.is_hunk_reviewed(&path, &removed_key));
    }

    #[test]
    fn should_preserve_reviewed_hunks_for_transient_diff_views() {
        let mut session = test_session();
        let full = test_diff_file(
            "src/main.rs",
            vec![test_hunk(10, "first"), test_hunk(20, "second")],
        );
        let path = full.display_path().clone();
        let first_key = full.hunk_review_key(0).unwrap();
        let second_key = full.hunk_review_key(1).unwrap();

        session.add_diff_file(&full);
        let review = session.get_file_mut(&path).unwrap();
        review.toggle_hunk_reviewed(first_key.clone());
        review.toggle_hunk_reviewed(second_key.clone());

        let subset = test_diff_file("src/main.rs", vec![test_hunk(10, "first")]);
        session.add_diff_file_preserving_hunks(&subset);

        assert!(session.is_hunk_reviewed(&path, &first_key));
        assert!(session.is_hunk_reviewed(&path, &second_key));
    }

    #[test]
    fn should_reset_reviewed_when_legacy_session_has_no_hash() {
        let mut session = test_session();
        let path = PathBuf::from("legacy.rs");

        // Simulate a legacy session entry without content_hash.
        session.files.insert(
            path.clone(),
            FileReview {
                path: path.clone(),
                reviewed: true,
                status: FileStatus::Modified,
                file_comments: Vec::new(),
                line_comments: HashMap::new(),
                reviewed_hunks: BTreeSet::new(),
                content_hash: None,
                reviewed_diffs: BTreeSet::new(),
                reviewed_diff_hunks: BTreeMap::new(),
            },
        );

        let invalidated = session.add_file(path.clone(), FileStatus::Modified, 999);
        assert!(invalidated);
        assert!(!session.is_file_reviewed(&path));
        assert_eq!(session.files.get(&path).unwrap().content_hash, Some(999));
    }

    #[cfg(unix)]
    #[test]
    fn should_round_trip_checkout_path_and_keep_utf8_json_compatible() {
        use std::os::unix::ffi::OsStrExt;

        let mut session = test_session();
        let legacy = serde_json::to_value(&session).unwrap();
        assert_eq!(legacy["repo_path"], "/repo");
        let loaded: ReviewSession = serde_json::from_value(legacy).unwrap();
        assert_eq!(loaded.repo_path, PathBuf::from("/repo"));

        session.repo_path = PathBuf::from(std::ffi::OsStr::from_bytes(b"/repo-\xff"));
        let json = serde_json::to_string(&session).unwrap();
        let loaded: ReviewSession = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.repo_path, session.repo_path);
    }

    #[cfg(unix)]
    #[test]
    fn should_round_trip_non_utf8_file_paths() {
        use std::os::unix::ffi::OsStringExt;
        let bad = PathBuf::from(std::ffi::OsString::from_vec(b"caf\xe9.txt".to_vec()));
        let mut session = test_session();
        session.add_file(bad.clone(), FileStatus::Modified, 1);
        session.add_file(PathBuf::from("src/main.rs"), FileStatus::Modified, 2);

        let json = serde_json::to_string(&session).expect("non-UTF-8 path must serialize");
        let loaded: ReviewSession = serde_json::from_str(&json).unwrap();

        assert!(loaded.files.contains_key(&bad));
        assert_eq!(loaded.files[&bad].path, bad);
        assert!(loaded.files.contains_key(&PathBuf::from("src/main.rs")));
        assert!(json.contains("\"src/main.rs\""));
    }
}
