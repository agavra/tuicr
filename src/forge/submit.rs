//! Cross-forge submission logic for tuicr-authored reviews.
//!
//! This module converts a set of local-draft `Comment`s plus the parsed PR
//! diff into a forge-agnostic `MappedComment` stream that downstream code
//! (currently the GitHub payload builder) consumes. The mapping rules and
//! body/footer formatting live here so future forge backends inherit them.
//!
//! PR 5 wires the local preflight, resolver, and final-confirmation modal
//! against these types. The actual `gh api` call is deferred to PR 6.

use std::path::PathBuf;

use crate::app::{
    CommentTypeDefinition, resolve_comment_type_label, resolve_comment_type_raw_label,
};
use crate::config::ForgeConfig;
use crate::model::comment::{Comment, CommentType};
use crate::model::{DiffFile, FileStatus, LineOrigin, LineRange, LineSide};

/// The `[forge]` settings plus the config-resolved comment types. The types
/// are needed because `CommentType` carries only an id — the user-facing
/// `label` lives on [`CommentTypeDefinition`].
#[derive(Debug, Clone, Copy)]
pub struct SubmitContext<'a> {
    pub forge: &'a ForgeConfig,
    pub comment_types: &'a [CommentTypeDefinition],
}

impl<'a> SubmitContext<'a> {
    pub fn new(forge: &'a ForgeConfig, comment_types: &'a [CommentTypeDefinition]) -> Self {
        Self {
            forge,
            comment_types,
        }
    }

    /// The type prefix rendered through `forge.comment_type_format`, or an
    /// empty string for `None`. Independent of `comment_type_prefix` so the
    /// submit modals can preview it.
    pub fn type_tag(&self, comment_type: &CommentType) -> String {
        let raw = resolve_comment_type_raw_label(comment_type, self.comment_types);
        if raw.is_empty() {
            return String::new();
        }
        self.forge
            .comment_type_format
            .replace(
                "{LABEL}",
                &resolve_comment_type_label(comment_type, self.comment_types),
            )
            .replace("{label}", &raw)
    }
}

/// Which forge review event a `:submit*` command corresponds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitEvent {
    /// `:submit` / `:submit comment` — publish a `COMMENT` review.
    Comment,
    /// `:submit approve` — publish an `APPROVE` review.
    Approve,
    /// `:submit request-changes` — publish a `REQUEST_CHANGES` review.
    RequestChanges,
    /// `:submit draft` — create a pending GitHub review (no `event` field).
    Draft,
}

impl SubmitEvent {
    /// GitHub `event` field value, if any. `Draft` returns `None` because the
    /// pending-review behavior is triggered by omitting `event`.
    pub fn github_event(self) -> Option<&'static str> {
        match self {
            SubmitEvent::Comment => Some("COMMENT"),
            SubmitEvent::Approve => Some("APPROVE"),
            SubmitEvent::RequestChanges => Some("REQUEST_CHANGES"),
            SubmitEvent::Draft => None,
        }
    }

    /// Short human-readable label for the confirmation modal.
    pub fn human_label(self) -> &'static str {
        match self {
            SubmitEvent::Comment => "Comment",
            SubmitEvent::Approve => "Approve",
            SubmitEvent::RequestChanges => "Request changes",
            SubmitEvent::Draft => "Draft (pending review)",
        }
    }
}

/// GitHub's per-comment `side` field. Maps 1:1 to `LineSide`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhSide {
    Left,
    Right,
}

impl GhSide {
    pub fn as_str(self) -> &'static str {
        match self {
            GhSide::Left => "LEFT",
            GhSide::Right => "RIGHT",
        }
    }
}

impl From<LineSide> for GhSide {
    fn from(value: LineSide) -> Self {
        match value {
            LineSide::Old => GhSide::Left,
            LineSide::New => GhSide::Right,
        }
    }
}

/// A diff line addressed in both files' line counters, plus how it changed.
///
/// GitLab identifies a diff line by `line_code` — `sha1(path)_<old>_<new>`
/// built from the running counters at that point in the diff, so an added line
/// still carries the old-side counter it was inserted at, and a deleted line
/// the new-side counter it sits before. Neither is recoverable from a single
/// line number, which is why range endpoints carry this instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffAnchor {
    pub old_line: u32,
    pub new_line: u32,
    pub origin: LineOrigin,
}

impl DiffAnchor {
    /// Line number on the opposite side, for context lines only. Added and
    /// deleted lines occupy a single side, so GitLab gets no counterpart.
    pub fn counterpart_line(&self, side: LineSide) -> Option<u32> {
        match (self.origin, side) {
            (LineOrigin::Context, LineSide::New) => Some(self.old_line),
            (LineOrigin::Context, LineSide::Old) => Some(self.new_line),
            _ => None,
        }
    }
}

/// Both ends of a multi-line selection, addressed in both line counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeAnchors {
    pub start: DiffAnchor,
    pub end: DiffAnchor,
}

/// A single inline review comment ready to be serialized into GitHub's
/// `comments` array. Bodies already include the `[TYPE]` prefix when the
/// active `ForgeConfig` enables it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineComment {
    pub path: PathBuf,
    pub line: u32,
    pub side: GhSide,
    /// Line number on the *other* diff side for context (unchanged) lines.
    /// `None` for purely added or deleted lines. GitLab requires both
    /// `old_line` and `new_line` in the position object for context lines;
    /// GitHub ignores this field.
    pub counterpart_line: Option<u32>,
    /// Multi-line range start. `None` for single-line comments.
    pub start_line: Option<u32>,
    pub start_side: Option<GhSide>,
    /// Both ends of the range in old/new counters. GitLab's `line_range` needs
    /// a `line_code` per endpoint, which `line`/`start_line` alone cannot
    /// produce. `None` for single-line comments; GitHub ignores it.
    pub range_anchors: Option<RangeAnchors>,
    /// Old (base-side) path when the file was renamed. `None` for unchanged
    /// names; consumers should fall back to `path` for both sides. GitLab
    /// positions need both `old_path` and `new_path`; GitHub uses only
    /// `path`.
    pub old_path: Option<PathBuf>,
    pub body: String,
    /// Source `Comment.id` this inline was derived from. Used after a
    /// successful submit to flip the comment's lifecycle state. INTERNAL —
    /// the forge payload builders do not include it in the request body.
    pub comment_id: String,
}

/// A local draft reply ready to be posted into an existing forge review
/// thread (`Comment::reply_to`). It needs no diff anchor: the thread has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadReply {
    /// `RemoteReviewThread::id` of the thread the reply goes into.
    pub thread_id: String,
    pub body: String,
    /// Source `Comment.id`, for the lifecycle writes after a successful submit.
    pub comment_id: String,
}

/// The reply `comment` posts, with the same `[TYPE]` prefix an inline comment
/// gets; `None` when it is not a reply.
pub fn map_reply(comment: &Comment, ctx: SubmitContext<'_>) -> Option<ThreadReply> {
    let target = comment.reply_to.as_ref()?;
    Some(ThreadReply {
        thread_id: target.thread_id.clone(),
        body: build_inline_body(comment, false, ctx),
        comment_id: comment.id.clone(),
    })
}

/// Why the mapper could not produce an inline comment for a given local
/// `Comment`. Used by the resolver UI to explain the choice to the user and
/// to seed the "Unplaced comments" summary section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnmappableReason {
    /// Range spans both Old and Deletion sides — GitHub multi-line comments
    /// must stay on a single side.
    MixedSideRange,
    /// File-level comment, but the file has no first-valid line anchor on
    /// the New side (binary, too-large, or pure deletion with no Old line).
    FileLevelNoAnchor,
    /// The file is binary; no anchor can be derived.
    BinaryFile,
    /// The file exceeded the renderer's too-large threshold and was not
    /// diffed.
    TooLargeFile,
    /// The cursor line was outside any hunk's coverage. Should not happen
    /// for line comments authored through tuicr today, but we keep the
    /// variant so the resolver can surface a clear message if it ever does.
    LineNotInDiff,
    /// The comment is on a commit message, which is not a file of the PR
    /// diff. tuicr posts no inline comments there.
    CommitMessage,
}

impl UnmappableReason {
    pub fn human_label(&self) -> &'static str {
        match self {
            UnmappableReason::MixedSideRange => "range spans both diff sides",
            UnmappableReason::FileLevelNoAnchor => "no valid anchor line",
            UnmappableReason::BinaryFile => "binary file",
            UnmappableReason::TooLargeFile => "file too large",
            UnmappableReason::LineNotInDiff => "line not in current diff",
            UnmappableReason::CommitMessage => "commit message comments are not posted inline",
        }
    }
}

/// Outcome of mapping one local `Comment` against the displayed diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappedComment {
    Inline(InlineComment),
    Unmappable {
        comment: Comment,
        file: PathBuf,
        reason: UnmappableReason,
    },
}

/// Compute the inline body for `comment` honoring the `[TYPE]` prefix toggle.
/// File-level bodies are prefixed `[TYPE] File-level:`.
fn build_inline_body(comment: &Comment, file_level: bool, ctx: SubmitContext<'_>) -> String {
    if !ctx.forge.comment_type_prefix {
        return comment.content.clone();
    }
    // `None` comments carry no `[TYPE]` tag, but file-level ones keep the
    // `File-level:` marker so the reader still knows where the comment applies.
    let type_tag = ctx.type_tag(&comment.comment_type);
    let prefix = if file_level {
        format!("{type_tag}File-level: ")
    } else {
        type_tag
    };
    let separator = if !prefix.is_empty() && comment.content.trim_start().starts_with("```") {
        "\n"
    } else {
        ""
    };
    format!("{prefix}{separator}{body}", body = comment.content)
}

/// Where a local comment is anchored. The caller knows this from how it
/// walked the session (`file_comments` vs `line_comments[key]`); supplying
/// it explicitly avoids inferring file-level-ness from missing fields on
/// `Comment` (which is wrong: `line_comments` entries don't carry their
/// line on the `Comment` — the HashMap key holds it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentAnchor {
    /// File-level comment — no line anchor. Falls back to first valid line.
    FileLevel,
    /// Single-line comment anchored at `line` on `side`.
    Line { line: u32, side: LineSide },
    /// Multi-line range. Range info comes from `comment.line_range`.
    Range,
}

/// Map a single local `Comment` to either an inline GitHub comment or an
/// `Unmappable` outcome. `file` must be the diff file that produced this
/// comment (lookup is the caller's responsibility — it owns the current
/// displayed `diff_files`).
pub fn map_comment(
    comment: &Comment,
    anchor: CommentAnchor,
    file: &DiffFile,
    ctx: SubmitContext<'_>,
) -> MappedComment {
    let path = file.display_path().clone();

    if file.is_binary {
        return MappedComment::Unmappable {
            comment: comment.clone(),
            file: path,
            reason: UnmappableReason::BinaryFile,
        };
    }
    if file.is_too_large {
        return MappedComment::Unmappable {
            comment: comment.clone(),
            file: path,
            reason: UnmappableReason::TooLargeFile,
        };
    }

    let old_path = renamed_old_path(file);
    match anchor {
        CommentAnchor::FileLevel => match file.first_valid_line(LineSide::New) {
            Some(line) => {
                // Context lines include both new_line and old_line in the
                // GitLab position object.
                let counterpart_line = find_diff_anchor(file, line, LineSide::New)
                    .and_then(|a| a.counterpart_line(LineSide::New));
                MappedComment::Inline(InlineComment {
                    path,
                    line,
                    side: GhSide::Right,
                    counterpart_line,
                    start_line: None,
                    start_side: None,
                    range_anchors: None,
                    old_path,
                    body: build_inline_body(comment, true, ctx),
                    comment_id: comment.id.clone(),
                })
            }
            None => MappedComment::Unmappable {
                comment: comment.clone(),
                file: path,
                reason: UnmappableReason::FileLevelNoAnchor,
            },
        },
        CommentAnchor::Range => match comment.line_range {
            Some(range) => map_range(comment, file, ctx, range),
            None => MappedComment::Unmappable {
                comment: comment.clone(),
                file: path,
                reason: UnmappableReason::MixedSideRange,
            },
        },
        CommentAnchor::Line { line, side } => match find_diff_anchor(file, line, side) {
            None => MappedComment::Unmappable {
                comment: comment.clone(),
                file: path,
                reason: UnmappableReason::LineNotInDiff,
            },
            Some(found) => MappedComment::Inline(InlineComment {
                path,
                line,
                side: side.into(),
                counterpart_line: found.counterpart_line(side),
                start_line: None,
                start_side: None,
                range_anchors: None,
                old_path,
                body: build_inline_body(comment, false, ctx),
                comment_id: comment.id.clone(),
            }),
        },
    }
}

/// Old (base-side) path for a renamed/copied file when it differs from the
/// display path. `None` for unchanged paths so downstream consumers know to
/// fall back to `path` for both sides of the GitLab position payload.
fn renamed_old_path(file: &DiffFile) -> Option<PathBuf> {
    if !matches!(file.status, FileStatus::Renamed | FileStatus::Copied) {
        return None;
    }
    let old = file.old_path.as_ref()?;
    let new = file.new_path.as_ref()?;
    if old == new { None } else { Some(old.clone()) }
}

/// Locate `line` on `side` and report both of its diff counters.
///
/// Counters come from the per-line numbers the diff parser recorded, so
/// expanded context lines stay correct. Only the side a line does not occupy
/// has to be inferred: an addition sits at the old counter following the last
/// old-bearing line, a deletion at the new counter following the last
/// new-bearing one. The hunk header supplies the seed when a hunk opens on a
/// changed line.
fn find_diff_anchor(file: &DiffFile, line: u32, side: LineSide) -> Option<DiffAnchor> {
    for hunk in &file.hunks {
        let mut last_old: Option<u32> = None;
        let mut last_new: Option<u32> = None;
        for dl in &hunk.lines {
            let old_line = dl
                .old_lineno
                .unwrap_or_else(|| last_old.map_or(hunk.old_start, |l| l + 1));
            let new_line = dl
                .new_lineno
                .unwrap_or_else(|| last_new.map_or(hunk.new_start, |l| l + 1));
            let candidate = match side {
                LineSide::New => dl.new_lineno,
                LineSide::Old => dl.old_lineno,
            };
            if candidate == Some(line) {
                return Some(DiffAnchor {
                    old_line,
                    new_line,
                    origin: dl.origin,
                });
            }
            if dl.old_lineno.is_some() {
                last_old = dl.old_lineno;
            }
            if dl.new_lineno.is_some() {
                last_new = dl.new_lineno;
            }
        }
    }
    None
}

/// Map a multi-line range comment, validating that the range sits on a
/// single diff side.
fn map_range(
    comment: &Comment,
    file: &DiffFile,
    ctx: SubmitContext<'_>,
    range: LineRange,
) -> MappedComment {
    let path = file.display_path().clone();
    let side = match comment.side {
        Some(s) => s,
        // No explicit side is treated as ambiguous for a range; surface it
        // through the resolver rather than guessing.
        None => {
            return MappedComment::Unmappable {
                comment: comment.clone(),
                file: path,
                reason: UnmappableReason::MixedSideRange,
            };
        }
    };

    // Verify both ends of the range exist on `side`. The hunks may not
    // contain every intermediate line (the user could have selected across
    // a gap), but the start and end must be anchorable.
    // Context lines count on either side, like single-line mapping.
    let (Some(start), Some(end)) = (
        find_diff_anchor(file, range.start, side),
        find_diff_anchor(file, range.end, side),
    ) else {
        return MappedComment::Unmappable {
            comment: comment.clone(),
            file: path,
            reason: UnmappableReason::MixedSideRange,
        };
    };

    let old_path = renamed_old_path(file);
    // A range anchored on a context line must name both sides in the position,
    // exactly like a single-line comment on that same line.
    if range.is_single() {
        return MappedComment::Inline(InlineComment {
            path,
            line: range.start,
            side: side.into(),
            counterpart_line: start.counterpart_line(side),
            start_line: None,
            start_side: None,
            range_anchors: None,
            old_path,
            body: build_inline_body(comment, false, ctx),
            comment_id: comment.id.clone(),
        });
    }

    let range_anchors = Some(RangeAnchors { start, end });

    MappedComment::Inline(InlineComment {
        path,
        line: range.end,
        side: side.into(),
        counterpart_line: end.counterpart_line(side),
        start_line: Some(range.start),
        start_side: Some(side.into()),
        range_anchors,
        old_path,
        body: build_inline_body(comment, false, ctx),
        comment_id: comment.id.clone(),
    })
}

/// Output of preflight — drives the resolver and confirmation modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightResult {
    pub event: SubmitEvent,
    pub mappable: Vec<InlineComment>,
    pub unmappable: Vec<UnmappableItem>,
    /// Originally-reviewed PR head SHA for the comments — `commit_id` in the
    /// GitHub payload. The caller captures this from `pr_session_key.head_sha`
    /// at preflight time so a subsequent reload does not steal the anchor.
    pub commit_id: String,
}

/// A bundled view of an unmappable comment together with the file path and
/// reason, for the resolver UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmappableItem {
    pub comment: Comment,
    pub file: PathBuf,
    pub reason: UnmappableReason,
}

/// What the resolver decided to do with an unmappable comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResolverAction {
    /// Render the comment into the review body under "Unplaced comments".
    /// Spec: default action for unmappable comments.
    #[default]
    MoveToSummary,
    /// Drop the comment from this submit entirely.
    Omit,
}

/// A single line in the "Unplaced comments" section of the review body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedToSummaryItem {
    pub comment: Comment,
    pub file: PathBuf,
}

/// Builds the GitHub review body. Returns an empty string when there's
/// nothing to say (no summary items, no footer, no review-level comments).
///
/// `review_level` are tuicr's review-level comments (`session.review_comments`)
/// already-formatted for the body. They appear above the unplaced section.
pub fn build_review_body(
    review_level: &[Comment],
    moved_to_summary: &[MovedToSummaryItem],
    ctx: SubmitContext<'_>,
) -> String {
    let mut sections: Vec<String> = Vec::new();

    if !review_level.is_empty() {
        let mut block = String::new();
        for (i, c) in review_level.iter().enumerate() {
            if i > 0 {
                block.push_str("\n\n");
            }
            if ctx.forge.comment_type_prefix {
                block.push_str(&ctx.type_tag(&c.comment_type));
            }
            block.push_str(&c.content);
        }
        sections.push(block);
    }

    if !moved_to_summary.is_empty() {
        let mut block = String::from("## Unplaced comments\n");
        for item in moved_to_summary {
            let prefix = if ctx.forge.comment_type_prefix {
                ctx.type_tag(&item.comment.comment_type)
            } else {
                String::new()
            };
            let path = item.file.display();
            block.push_str(&format!(
                "- {prefix}{path}: {body}\n",
                body = item.comment.content
            ));
        }
        // strip trailing newline so join below produces one blank line, not two
        if block.ends_with('\n') {
            block.pop();
        }
        sections.push(block);
    }

    sections.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::comment::{Comment, CommentType, LineContext, LineRange, LineSide};
    use crate::model::diff_types::{DiffHunk, DiffLine, FileStatus, LineOrigin};
    use std::path::PathBuf;

    fn line(origin: LineOrigin, new: Option<u32>, old: Option<u32>) -> DiffLine {
        DiffLine {
            origin,
            content: String::new(),
            old_lineno: old,
            new_lineno: new,
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        }
    }

    fn hunk(lines: Vec<DiffLine>) -> DiffHunk {
        DiffHunk {
            header: "@@".to_string(),
            old_start: 1,
            old_count: 0,
            new_start: 1,
            new_count: 0,
            lines,
        }
    }

    fn file_with_hunks(hunks: Vec<DiffHunk>) -> DiffFile {
        DiffFile {
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash: 0,
        }
    }

    fn typical_file() -> DiffFile {
        file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Context, Some(10), Some(10)),
            line(LineOrigin::Deletion, None, Some(11)),
            line(LineOrigin::Addition, Some(11), None),
            line(LineOrigin::Context, Some(12), Some(12)),
        ])])
    }

    fn default_config() -> ForgeConfig {
        ForgeConfig::default()
    }

    /// `issue`/`note` label == id (most tests assert the uppercased id);
    /// `emoji` carries a distinct label to pin label passthrough.
    fn test_comment_types() -> Vec<CommentTypeDefinition> {
        vec![
            CommentTypeDefinition {
                id: "issue".to_string(),
                label: "issue".to_string(),
                definition: None,
                color: None,
            },
            CommentTypeDefinition {
                id: "note".to_string(),
                label: "note".to_string(),
                definition: None,
                color: None,
            },
            CommentTypeDefinition {
                id: "emoji".to_string(),
                label: "\u{1F4AC} note".to_string(),
                definition: None,
                color: None,
            },
        ]
    }

    fn ctx_of<'a>(forge: &'a ForgeConfig, types: &'a [CommentTypeDefinition]) -> SubmitContext<'a> {
        SubmitContext::new(forge, types)
    }

    fn comment_with_line(side: LineSide, new: Option<u32>, old: Option<u32>) -> Comment {
        let mut c = Comment::new(
            "needs work".to_string(),
            CommentType::from_id("issue"),
            Some(side),
        );
        c.line_context = Some(LineContext {
            new_line: new,
            old_line: old,
            content: String::new(),
        });
        c
    }

    fn comment_range(side: LineSide, range: LineRange) -> Comment {
        Comment::new_with_range(
            "ranged".to_string(),
            CommentType::from_id("note"),
            Some(side),
            range,
        )
    }

    fn comment_file_level() -> Comment {
        Comment::new(
            "module is messy".to_string(),
            CommentType::from_id("note"),
            None,
        )
    }

    /// Infer the `CommentAnchor` from a test fixture's `Comment` shape.
    /// Production callers (`App::start_submit`) build the anchor from the
    /// `line_comments` HashMap key, but tests construct the comment with
    /// `line_context` already populated, so we can reflect it.
    fn anchor_from(comment: &Comment) -> CommentAnchor {
        if comment.line_range.is_some() {
            return CommentAnchor::Range;
        }
        let side = comment.side.unwrap_or_default();
        let line = comment.line_context.as_ref().and_then(|ctx| match side {
            LineSide::New => ctx.new_line,
            LineSide::Old => ctx.old_line,
        });
        match line {
            Some(l) => CommentAnchor::Line { line: l, side },
            None => CommentAnchor::FileLevel,
        }
    }

    // first_valid_line on DiffFile

    #[test]
    fn should_return_first_addition_line_on_new_side() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Deletion, None, Some(11)),
            line(LineOrigin::Addition, Some(20), None),
            line(LineOrigin::Context, Some(21), Some(13)),
        ])]);
        assert_eq!(file.first_valid_line(LineSide::New), Some(20));
    }

    #[test]
    fn should_return_first_deletion_line_on_old_side() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Addition, Some(20), None),
            line(LineOrigin::Deletion, None, Some(11)),
            line(LineOrigin::Deletion, None, Some(12)),
        ])]);
        assert_eq!(file.first_valid_line(LineSide::Old), Some(11));
    }

    #[test]
    fn should_return_none_for_binary_file_first_valid_line() {
        let mut file = typical_file();
        file.is_binary = true;
        assert!(file.first_valid_line(LineSide::New).is_none());
    }

    #[test]
    fn should_return_none_for_too_large_file_first_valid_line() {
        let mut file = typical_file();
        file.is_too_large = true;
        assert!(file.first_valid_line(LineSide::New).is_none());
    }

    // Single-line mapping

    #[test]
    fn should_map_single_addition_line_to_right_side() {
        let comment = comment_with_line(LineSide::New, Some(11), None);
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &typical_file(),
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 11);
                assert_eq!(inline.side, GhSide::Right);
                assert_eq!(inline.start_line, None);
                assert_eq!(inline.start_side, None);
                assert!(inline.body.starts_with("[ISSUE] "));
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_map_single_context_line_to_right_side() {
        let comment = comment_with_line(LineSide::New, Some(10), Some(10));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &typical_file(),
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert!(matches!(
            mapped,
            MappedComment::Inline(InlineComment {
                side: GhSide::Right,
                line: 10,
                ..
            })
        ));
    }

    #[test]
    fn should_populate_counterpart_line_for_context_line() {
        // Context lines have both new_lineno and old_lineno set.
        // The counterpart is needed by GitLab to compute a valid line_code.
        let comment = comment_with_line(LineSide::New, Some(10), Some(10));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &typical_file(),
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 10);
                assert_eq!(inline.side, GhSide::Right);
                // old_lineno (10) must be populated as the counterpart so
                // GitLab receives both new_line and old_line in the position object.
                assert_eq!(inline.counterpart_line, Some(10));
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_not_populate_counterpart_line_for_addition_line() {
        // Addition lines only have new_lineno; no counterpart expected.
        let comment = comment_with_line(LineSide::New, Some(11), None);
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &typical_file(),
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 11);
                assert_eq!(inline.side, GhSide::Right);
                assert_eq!(inline.counterpart_line, None);
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_map_single_deletion_line_to_left_side() {
        let comment = comment_with_line(LineSide::Old, None, Some(11));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &typical_file(),
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 11);
                assert_eq!(inline.side, GhSide::Left);
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    // Range mapping

    #[test]
    fn should_map_new_side_range_to_right_start_and_end() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Addition, Some(10), None),
            line(LineOrigin::Addition, Some(11), None),
            line(LineOrigin::Addition, Some(12), None),
        ])]);
        let comment = comment_range(LineSide::New, LineRange::new(10, 12));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 12);
                assert_eq!(inline.start_line, Some(10));
                assert_eq!(inline.side, GhSide::Right);
                assert_eq!(inline.start_side, Some(GhSide::Right));
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_map_old_side_range_to_left_start_and_end() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Deletion, None, Some(20)),
            line(LineOrigin::Deletion, None, Some(21)),
            line(LineOrigin::Deletion, None, Some(22)),
        ])]);
        let comment = comment_range(LineSide::Old, LineRange::new(20, 22));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 22);
                assert_eq!(inline.start_line, Some(20));
                assert_eq!(inline.side, GhSide::Left);
                assert_eq!(inline.start_side, Some(GhSide::Left));
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_flatten_single_line_range_to_inline_without_start_fields() {
        let file = file_with_hunks(vec![hunk(vec![line(LineOrigin::Addition, Some(15), None)])]);
        let comment = comment_range(LineSide::New, LineRange::single(15));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 15);
                assert_eq!(inline.start_line, None);
                assert_eq!(inline.start_side, None);
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_anchor_range_endpoints_in_both_line_counters() {
        // An added line still sits at an old-side counter: GitLab's line code
        // for line 11 here is built from (10, 11), not (0, 11).
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Context, Some(9), Some(9)),
            line(LineOrigin::Addition, Some(10), None),
            line(LineOrigin::Addition, Some(11), None),
        ])]);
        let comment = comment_range(LineSide::New, LineRange::new(10, 11));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                let anchors = inline.range_anchors.expect("range anchors");
                assert_eq!(
                    anchors.start,
                    DiffAnchor {
                        old_line: 10,
                        new_line: 10,
                        origin: LineOrigin::Addition
                    }
                );
                assert_eq!(
                    anchors.end,
                    DiffAnchor {
                        old_line: 10,
                        new_line: 11,
                        origin: LineOrigin::Addition
                    }
                );
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_populate_counterpart_line_for_range_ending_on_context_line() {
        // GitLab needs both old_line and new_line in the position when the
        // anchor is a context line, range comments included.
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Addition, Some(10), None),
            line(LineOrigin::Addition, Some(11), None),
            line(LineOrigin::Context, Some(12), Some(7)),
        ])]);
        let comment = comment_range(LineSide::New, LineRange::new(10, 12));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.counterpart_line, Some(7));
                let anchors = inline.range_anchors.expect("range anchors");
                assert_eq!(
                    anchors.end,
                    DiffAnchor {
                        old_line: 7,
                        new_line: 12,
                        origin: LineOrigin::Context
                    }
                );
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_mark_mixed_side_range_as_unmappable() {
        // Range claims New side but file only has Old-side lines at 20-22.
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Deletion, None, Some(20)),
            line(LineOrigin::Deletion, None, Some(21)),
            line(LineOrigin::Deletion, None, Some(22)),
        ])]);
        let comment = comment_range(LineSide::New, LineRange::new(20, 22));
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Unmappable { reason, .. } => {
                assert_eq!(reason, UnmappableReason::MixedSideRange);
            }
            other => panic!("expected Unmappable, got {other:?}"),
        }
    }

    #[test]
    fn should_map_old_side_range_over_deletion_and_context_lines() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Deletion, None, Some(11)),
            line(LineOrigin::Context, Some(11), Some(12)),
            line(LineOrigin::Context, Some(12), Some(13)),
        ])]);
        for range in [LineRange::new(11, 12), LineRange::new(12, 13)] {
            let comment = comment_range(LineSide::Old, range);
            let mapped = map_comment(
                &comment,
                anchor_from(&comment),
                &file,
                ctx_of(&default_config(), &test_comment_types()),
            );
            match mapped {
                MappedComment::Inline(ic) => {
                    assert_eq!(ic.start_line, Some(range.start));
                    assert_eq!(ic.line, range.end);
                    assert_eq!(ic.side, GhSide::Left);
                }
                other => panic!("expected Inline for {range:?}, got {other:?}"),
            }
        }
    }

    fn range_result(file: &DiffFile, side: LineSide, range: LineRange) -> MappedComment {
        let comment = comment_range(side, range);
        map_comment(
            &comment,
            anchor_from(&comment),
            file,
            ctx_of(&default_config(), &test_comment_types()),
        )
    }

    #[test]
    fn should_mark_range_with_only_start_on_side_as_unmappable() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Addition, Some(10), None),
            line(LineOrigin::Deletion, None, Some(20)),
        ])]);
        match range_result(&file, LineSide::New, LineRange::new(10, 20)) {
            MappedComment::Unmappable { reason, .. } => {
                assert_eq!(reason, UnmappableReason::MixedSideRange)
            }
            other => panic!("expected Unmappable, got {other:?}"),
        }
    }

    #[test]
    fn should_mark_range_with_only_end_on_side_as_unmappable() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Deletion, None, Some(20)),
            line(LineOrigin::Addition, Some(30), None),
        ])]);
        match range_result(&file, LineSide::New, LineRange::new(20, 30)) {
            MappedComment::Unmappable { reason, .. } => {
                assert_eq!(reason, UnmappableReason::MixedSideRange)
            }
            other => panic!("expected Unmappable, got {other:?}"),
        }
    }

    #[test]
    fn should_anchor_old_side_range_from_context_to_deletion() {
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Context, Some(4), Some(5)),
            line(LineOrigin::Deletion, None, Some(6)),
        ])]);
        match range_result(&file, LineSide::Old, LineRange::new(5, 6)) {
            MappedComment::Inline(ic) => {
                // End is a deletion: no counterpart.
                assert_eq!(ic.counterpart_line, None);
                assert_eq!(ic.side, GhSide::Left);
                let a = ic.range_anchors.expect("anchors");
                assert_eq!(
                    a.start,
                    DiffAnchor {
                        old_line: 5,
                        new_line: 4,
                        origin: LineOrigin::Context
                    }
                );
                assert_eq!(a.start.counterpart_line(LineSide::Old), Some(4));
                assert_eq!(
                    a.end,
                    DiffAnchor {
                        old_line: 6,
                        new_line: 5,
                        origin: LineOrigin::Deletion
                    }
                );
                assert_eq!(a.end.counterpart_line(LineSide::Old), None);
            }
            other => panic!("expected Inline, got {other:?}"),
        }
        // Reverse: ending on context gives the new-side counterpart.
        let file = file_with_hunks(vec![hunk(vec![
            line(LineOrigin::Deletion, None, Some(6)),
            line(LineOrigin::Context, Some(6), Some(7)),
        ])]);
        match range_result(&file, LineSide::Old, LineRange::new(6, 7)) {
            MappedComment::Inline(ic) => assert_eq!(ic.counterpart_line, Some(6)),
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_resolve_type_label_from_config_then_id() {
        let types = test_comment_types();
        let config = default_config();
        let ctx = ctx_of(&config, &types);
        assert_eq!(ctx.type_tag(&CommentType::None), "");
        let custom = vec![CommentTypeDefinition {
            id: "issue".into(),
            label: "bug".into(),
            definition: None,
            color: None,
        }];
        let ctx = ctx_of(&config, &custom);
        assert_eq!(ctx.type_tag(&CommentType::from_id("issue")), "[BUG] ");
        assert_eq!(ctx.type_tag(&CommentType::from_id("note")), "[NOTE] ");
    }

    // File-level mapping

    #[test]
    fn should_anchor_file_level_to_first_valid_new_line() {
        let comment = comment_file_level();
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &typical_file(),
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert_eq!(inline.line, 10);
                assert_eq!(inline.side, GhSide::Right);
                assert!(inline.body.starts_with("[NOTE] File-level: "));
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_mark_file_level_without_new_anchor_as_unmappable() {
        // Pure deletion file: nothing on the New side.
        let file = file_with_hunks(vec![hunk(vec![line(LineOrigin::Deletion, None, Some(5))])]);
        let comment = comment_file_level();
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        match mapped {
            MappedComment::Unmappable { reason, .. } => {
                assert_eq!(reason, UnmappableReason::FileLevelNoAnchor);
            }
            other => panic!("expected Unmappable, got {other:?}"),
        }
    }

    #[test]
    fn should_mark_binary_file_comment_as_unmappable() {
        let mut file = typical_file();
        file.is_binary = true;
        let comment = comment_with_line(LineSide::New, Some(11), None);
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert!(matches!(
            mapped,
            MappedComment::Unmappable {
                reason: UnmappableReason::BinaryFile,
                ..
            }
        ));
    }

    #[test]
    fn should_mark_too_large_file_comment_as_unmappable() {
        let mut file = typical_file();
        file.is_too_large = true;
        let comment = comment_file_level();
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &file,
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert!(matches!(
            mapped,
            MappedComment::Unmappable {
                reason: UnmappableReason::TooLargeFile,
                ..
            }
        ));
    }

    // Body prefix toggle

    #[test]
    fn should_keep_suggestion_fence_on_its_own_line_after_type_prefix() {
        let comment = note("```suggestion\nreplacement\n```");
        assert_eq!(
            build_inline_body(
                &comment,
                false,
                ctx_of(&default_config(), &test_comment_types())
            ),
            "[NOTE] \n```suggestion\nreplacement\n```"
        );
    }

    #[test]
    fn should_omit_type_prefix_when_config_disables_it() {
        let comment = comment_with_line(LineSide::New, Some(11), None);
        let cfg = ForgeConfig {
            comment_type_prefix: false,
            ..ForgeConfig::default()
        };
        let mapped = map_comment(
            &comment,
            anchor_from(&comment),
            &typical_file(),
            ctx_of(&cfg, &test_comment_types()),
        );
        match mapped {
            MappedComment::Inline(inline) => {
                assert!(!inline.body.contains("[ISSUE]"));
                assert_eq!(inline.body, "needs work");
            }
            other => panic!("expected Inline, got {other:?}"),
        }
    }

    #[test]
    fn should_map_a_reply_to_its_thread_with_the_type_prefix() {
        let mut comment = note("done");
        assert_eq!(
            map_reply(&comment, ctx_of(&default_config(), &test_comment_types())),
            None
        );
        comment.reply_to = Some(crate::model::ThreadReplyTarget {
            thread_id: "PRRT_1".to_string(),
            author: None,
        });
        let reply = map_reply(&comment, ctx_of(&default_config(), &test_comment_types()));
        assert_eq!(
            reply,
            Some(ThreadReply {
                thread_id: "PRRT_1".to_string(),
                body: "[NOTE] done".to_string(),
                comment_id: comment.id.clone(),
            })
        );
    }

    // build_review_body

    fn note(content: &str) -> Comment {
        Comment::new(content.to_string(), CommentType::from_id("note"), None)
    }

    #[test]
    fn should_return_empty_body_when_no_inputs() {
        let body = build_review_body(&[], &[], ctx_of(&default_config(), &test_comment_types()));
        assert_eq!(body, "");
    }

    #[test]
    fn should_render_review_level_comments_with_type_prefix() {
        let comments = vec![note("first"), note("second")];
        let body = build_review_body(
            &comments,
            &[],
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert_eq!(body, "[NOTE] first\n\n[NOTE] second");
    }

    #[test]
    fn should_render_unplaced_comments_section() {
        let item = MovedToSummaryItem {
            comment: Comment::new("kaboom".to_string(), CommentType::from_id("issue"), None),
            file: PathBuf::from("src/lib.rs"),
        };
        let body = build_review_body(
            &[],
            &[item],
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert!(body.contains("## Unplaced comments"));
        assert!(body.contains("- [ISSUE] src/lib.rs: kaboom"));
    }

    #[test]
    fn should_render_review_level_above_unplaced_section() {
        let review = vec![note("top")];
        let summary = vec![MovedToSummaryItem {
            comment: Comment::new("middle".to_string(), CommentType::from_id("note"), None),
            file: PathBuf::from("a.rs"),
        }];
        let body = build_review_body(
            &review,
            &summary,
            ctx_of(&default_config(), &test_comment_types()),
        );
        let top = body.find("[NOTE] top").expect("review comment");
        let middle = body.find("## Unplaced comments").expect("unplaced section");
        assert!(top < middle, "section ordering: {body}");
    }

    #[test]
    fn should_omit_type_prefix_in_body_when_disabled() {
        let cfg = ForgeConfig {
            comment_type_prefix: false,
            ..ForgeConfig::default()
        };
        let comments = vec![note("just text")];
        let body = build_review_body(&comments, &[], ctx_of(&cfg, &test_comment_types()));
        assert_eq!(body, "just text");
    }

    #[test]
    fn should_omit_type_prefix_for_none_typed_comments_even_when_enabled() {
        let comments = vec![Comment::new("untyped".to_string(), CommentType::None, None)];
        let summary = vec![MovedToSummaryItem {
            comment: Comment::new("also untyped".to_string(), CommentType::None, None),
            file: PathBuf::from("a.rs"),
        }];
        let body = build_review_body(
            &comments,
            &summary,
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert!(!body.contains('['), "no type tag expected on None: {body}");
        assert!(body.contains("untyped"));
        assert!(body.contains("- a.rs: also untyped"));
    }

    #[test]
    fn build_inline_body_omits_tag_for_none_but_keeps_file_level_marker() {
        let comment = Comment::new("untyped".to_string(), CommentType::None, None);
        // Line-level: raw content, no `[TYPE]`.
        assert_eq!(
            build_inline_body(
                &comment,
                false,
                ctx_of(&default_config(), &test_comment_types())
            ),
            "untyped"
        );
        // File-level: keep the `File-level:` marker, drop the `[TYPE]`.
        assert_eq!(
            build_inline_body(
                &comment,
                true,
                ctx_of(&default_config(), &test_comment_types())
            ),
            "File-level: untyped"
        );
    }

    #[test]
    fn should_use_configured_label_for_type_prefix_on_submit() {
        let comment = Comment::new("looks odd".to_string(), CommentType::from_id("emoji"), None);
        assert_eq!(
            build_inline_body(
                &comment,
                false,
                ctx_of(&default_config(), &test_comment_types())
            ),
            "[💬 NOTE] looks odd"
        );
        assert_eq!(
            build_inline_body(
                &comment,
                true,
                ctx_of(&default_config(), &test_comment_types())
            ),
            "[💬 NOTE] File-level: looks odd"
        );
    }

    #[test]
    fn should_fall_back_to_uppercased_id_for_unconfigured_type() {
        let comment = Comment::new("fix".to_string(), CommentType::from_id("ghost"), None);
        assert_eq!(
            build_inline_body(
                &comment,
                false,
                ctx_of(&default_config(), &test_comment_types())
            ),
            "[GHOST] fix"
        );
    }

    #[test]
    fn should_use_configured_label_in_review_body_and_unplaced_summary() {
        let comments = vec![Comment::new(
            "a thought".to_string(),
            CommentType::from_id("emoji"),
            None,
        )];
        let body = build_review_body(
            &comments,
            &[],
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert!(body.contains("[💬 NOTE] a thought"), "body was: {body}");

        let item = MovedToSummaryItem {
            comment: Comment::new("unplaced".to_string(), CommentType::from_id("emoji"), None),
            file: PathBuf::from("a.rs"),
        };
        let body = build_review_body(
            &[],
            &[item],
            ctx_of(&default_config(), &test_comment_types()),
        );
        assert!(
            body.contains("[💬 NOTE] a.rs: unplaced"),
            "body was: {body}"
        );
    }

    #[test]
    fn should_render_type_prefix_through_configured_format() {
        let types = vec![CommentTypeDefinition {
            id: "nit".into(),
            label: "nitpick (non-blocking)".into(),
            definition: None,
            color: None,
        }];
        let cases = [
            ("[{LABEL}] ", "[NITPICK (NON-BLOCKING)] tidy"),
            ("**{label}:** ", "**nitpick (non-blocking):** tidy"),
            ("{label}: ", "nitpick (non-blocking): tidy"),
        ];
        for (format, want) in cases {
            let cfg = ForgeConfig {
                comment_type_format: format.to_string(),
                ..ForgeConfig::default()
            };
            let ctx = ctx_of(&cfg, &types);
            let comment = Comment::new("tidy".to_string(), CommentType::from_id("nit"), None);
            assert_eq!(build_inline_body(&comment, false, ctx), want, "{format}");
            assert!(
                build_review_body(std::slice::from_ref(&comment), &[], ctx).starts_with(want),
                "{format}"
            );
        }
    }

    #[test]
    fn should_render_unconfigured_type_id_through_lowercase_format() {
        let cfg = ForgeConfig {
            comment_type_format: "{label}: ".to_string(),
            ..ForgeConfig::default()
        };
        let comment = Comment::new("fix".to_string(), CommentType::from_id("ghost"), None);
        assert_eq!(
            build_inline_body(&comment, true, ctx_of(&cfg, &test_comment_types())),
            "ghost: File-level: fix"
        );
        assert_eq!(
            ctx_of(&cfg, &test_comment_types()).type_tag(&CommentType::None),
            ""
        );
    }

    // SubmitEvent

    #[test]
    fn should_map_each_event_to_correct_github_field() {
        assert_eq!(SubmitEvent::Comment.github_event(), Some("COMMENT"));
        assert_eq!(SubmitEvent::Approve.github_event(), Some("APPROVE"));
        assert_eq!(
            SubmitEvent::RequestChanges.github_event(),
            Some("REQUEST_CHANGES")
        );
        assert_eq!(SubmitEvent::Draft.github_event(), None);
    }
}
