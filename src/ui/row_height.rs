//! Wrap-aware visual row-height helper for a single annotation.
//!
//! `annotation_row_height(app, idx)` returns the same number of terminal
//! rows the diff renderer will emit for `line_annotations[idx]` at the
//! current `viewport_width` and `wrap_lines`. It mirrors the renderer's
//! single wrap pass logical-line by logical-line so that jumps (zz, G,
//! paging) can sum heights without re-running the renderer.
//!
//! Every rendered-body format string used to reconstruct a row lives
//! once, in the renderer's shared text builders in `ui::diff_view`; this
//! module only calls them and concatenates the parts.
//! Local comment-box annotations are pre-wrapped by `format_comment_lines`,
//! so each is exactly one row. Remote comment rows are not pre-wrapped; their
//! formatted spans are measured here with the same outer wrap pass used by
//! the renderers.

use ratatui::text::{Line, Span};

use crate::app::{AnnotatedLine, App, DiffViewMode, WrapStyle, sbs_overhead};
use crate::model::LineSide;
use crate::ui::line_window::wrap_prefix;
use crate::ui::text_utils::{wrap_spans, wrap_spans_lead};
use crate::ui::{comment_panel, diff_view};

pub(crate) fn annotation_row_height(app: &App, idx: usize) -> usize {
    if !app.diff_state.wrap_lines {
        return 1;
    }
    let viewport_width = app.diff_state.viewport_width;
    if viewport_width == 0 {
        return 1;
    }
    // SBS parity: the renderer disables the entire wrap pass (including
    // non-content rows) when the per-side content width is 0, falling back
    // to height 1 for every row.
    if app.diff_view_mode == DiffViewMode::SideBySide && sbs_content_width(app, viewport_width) == 0
    {
        return 1;
    }
    let Some(annotation) = app.line_annotations.get(idx) else {
        return 1;
    };

    match annotation {
        AnnotatedLine::RemoteReviewSummaryLine { summary_idx } => app
            .forge_review_summaries
            .get(*summary_idx)
            .and_then(|summary| {
                let row = repeated_annotation_row(app, idx, annotation);
                comment_panel::format_remote_review_summary_lines(
                    &app.theme,
                    summary,
                    app.forge_kind(),
                )
                .into_iter()
                .nth(row)
            })
            .map_or(1, |line| formatted_line_height(line, viewport_width)),

        AnnotatedLine::RemoteThreadLine { thread_idx, .. } => app
            .forge_review_threads
            .get(*thread_idx)
            .and_then(|thread| {
                let muted = app
                    .session
                    .remote_comments_visibility
                    .render_decision(thread)
                    .unwrap_or(false);
                let row = repeated_annotation_row(app, idx, annotation);
                comment_panel::format_remote_thread_lines(
                    &app.theme,
                    thread,
                    muted,
                    app.forge_kind(),
                )
                .into_iter()
                .nth(row)
            })
            .map_or(1, |line| formatted_line_height(line, viewport_width)),

        // Pre-wrapped by comment_panel::wrap_segments to inner width - 1.
        AnnotatedLine::ReviewComment { .. }
        | AnnotatedLine::FileComment { .. }
        | AnnotatedLine::LineComment { .. }
        | AnnotatedLine::IssueComment { .. } => 1,

        // Commit-message prose renders full width, outside `sbs_meta`
        // (`render_commit_message_line_side_by_side`): indicator, two-space
        // indent, then the text, wrapped at the viewport width.
        AnnotatedLine::SideBySideLine {
            file_idx,
            hunk_idx,
            add_line_idx: Some(add),
            ..
        } if app.diff_view_mode == DiffViewMode::SideBySide
            && app
                .diff_files
                .get(*file_idx)
                .is_some_and(|f| f.is_commit_message) =>
        {
            let content = app
                .diff_files
                .get(*file_idx)
                .and_then(|f| f.hunks.get(*hunk_idx))
                .and_then(|h| h.lines.get(*add))
                .map(|dl| dl.content.as_str())
                .unwrap_or_default();
            let indicator = diff_view::cursor_indicator(idx, app.diff_state.cursor_line);
            wrap_len(&format!("{indicator}  {content}"), viewport_width)
        }

        AnnotatedLine::SideBySideLine {
            file_idx,
            hunk_idx,
            del_line_idx,
            add_line_idx,
            ..
        } if app.diff_view_mode == DiffViewMode::SideBySide => {
            let content_width = sbs_content_width(app, viewport_width);
            let height = app.diff_state.viewport_height;
            let (left, right) =
                sbs_row_contents(app, *file_idx, *hunk_idx, *del_line_idx, *add_line_idx);
            wrap_side_max(
                wrap_prefix(left, content_width, height),
                wrap_prefix(right, content_width, height),
                content_width,
            )
        }

        AnnotatedLine::ExpandedContext {
            gap_id,
            line_idx: li,
        } if app.diff_view_mode == DiffViewMode::SideBySide => {
            let content = app
                .get_expanded_line(gap_id, *li)
                .map(|dl| dl.content.as_str())
                .unwrap_or_default();
            let content_width = sbs_content_width(app, viewport_width);
            let content = wrap_prefix(content, content_width, app.diff_state.viewport_height);
            wrap_side_max(content, content, content_width)
        }

        AnnotatedLine::DiffLine { .. } | AnnotatedLine::ExpandedContext { .. }
            if app.diff_view_mode == DiffViewMode::Unified
                && app.wrap_style == WrapStyle::Gutter
                && viewport_width > crate::app::unified_gutter(app.lineno_width()) as usize =>
        {
            let content_width =
                viewport_width - crate::app::unified_gutter(app.lineno_width()) as usize;
            let content = app.content_for_side(idx, LineSide::New).unwrap_or_default();
            // Cut to the same prefix as the renderer, which sizes it by the
            // full viewport width.
            let content = wrap_prefix(content, viewport_width, app.diff_state.viewport_height);
            wrap_len(content, content_width)
        }

        AnnotatedLine::DiffLine { .. } | AnnotatedLine::ExpandedContext { .. }
            if app.diff_view_mode == DiffViewMode::Unified =>
        {
            // Flow: the row wraps from the left edge, but the gutter is not content.
            let text = full_row_text(app, idx, annotation);
            let lead = crate::app::unified_gutter(app.lineno_width()) as usize;
            wrap_spans_lead(&[Span::raw(text)], lead, viewport_width).len()
        }

        _ => {
            let text = full_row_text(app, idx, annotation);
            wrap_len(&text, viewport_width)
        }
    }
}

fn repeated_annotation_row(app: &App, idx: usize, annotation: &AnnotatedLine) -> usize {
    app.line_annotations[..idx]
        .iter()
        .rev()
        .take_while(|candidate| match (candidate, annotation) {
            (
                AnnotatedLine::RemoteReviewSummaryLine {
                    summary_idx: candidate,
                },
                AnnotatedLine::RemoteReviewSummaryLine { summary_idx },
            ) => candidate == summary_idx,
            (
                AnnotatedLine::RemoteThreadLine {
                    thread_idx: candidate,
                    ..
                },
                AnnotatedLine::RemoteThreadLine { thread_idx, .. },
            ) => candidate == thread_idx,
            _ => false,
        })
        .count()
}

fn formatted_line_height(mut line: Line<'static>, viewport_width: usize) -> usize {
    // Both renderers prepend a one-cell cursor indicator before passing the
    // logical line through their full-width outer wrap pass.
    line.spans.insert(0, Span::raw(" "));
    wrap_spans(&line.spans, viewport_width).len()
}

fn wrap_len(text: &str, width: usize) -> usize {
    wrap_spans(&[Span::raw(text.to_string())], width).len()
}

fn wrap_side_max(left: &str, right: &str, content_width: usize) -> usize {
    let l = wrap_len(left, content_width);
    let r = wrap_len(right, content_width);
    l.max(r).max(1)
}

fn sbs_content_width(app: &App, viewport_width: usize) -> usize {
    let lw = app.lineno_width();
    let overhead = sbs_overhead(lw) as usize;
    viewport_width.saturating_sub(overhead) / 2
}

fn sbs_row_contents<'a>(
    app: &'a App,
    file_idx: usize,
    hunk_idx: usize,
    del_line_idx: Option<usize>,
    add_line_idx: Option<usize>,
) -> (&'a str, &'a str) {
    let hunk = app
        .diff_files
        .get(file_idx)
        .and_then(|f| f.hunks.get(hunk_idx));
    let get = |i: Option<usize>| -> &'a str {
        i.and_then(|idx| hunk.and_then(|h| h.lines.get(idx)))
            .map(|dl| dl.content.as_str())
            .unwrap_or_default()
    };
    (get(del_line_idx), get(add_line_idx))
}

/// Reconstruct the concatenated text of a rendered logical line by calling
/// the same text builders the renderer uses. Used for the "wrap at full
/// inner width" branch: non-content rows, flow-wrapped unified content rows,
/// and gutter-wrapped ones when the viewport leaves no room beside the gutter.
fn full_row_text(app: &App, idx: usize, annotation: &AnnotatedLine) -> String {
    let lw = app.lineno_width();
    let indicator = diff_view::cursor_indicator(idx, app.diff_state.cursor_line);
    let indicator_spaced = diff_view::cursor_indicator_spaced(idx, app.diff_state.cursor_line);

    match annotation {
        AnnotatedLine::ReviewCommentsHeader => {
            format!(
                "{indicator_spaced}{}{}",
                diff_view::REVIEW_COMMENTS_HEADER_PREFIX,
                diff_view::HEADER_RULE
            )
        }

        AnnotatedLine::IssueCommentsHeader => {
            let number = app.pr_info.as_ref().map_or(0, |info| info.details.number);
            format!(
                "{indicator_spaced}═══ PR #{number} Comments {}",
                diff_view::HEADER_RULE
            )
        }

        // Reconstruct the concatenated text of the pre-built PR-info line so
        // the outer wrap pass counts the same rows the renderer emits.
        AnnotatedLine::PrInfoLine { line_idx: pr_line } => {
            let body: String = crate::ui::pr_info_panel::pr_info_display_lines(app)
                .get(*pr_line)
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect::<String>()
                })
                .unwrap_or_default();
            format!("{indicator_spaced}{body}")
        }

        AnnotatedLine::FileHeader { file_idx } => match app.diff_files.get(*file_idx) {
            Some(file) => format!(
                "{indicator_spaced}{}{}",
                diff_view::file_header_prefix_text(app, *file_idx, file),
                diff_view::HEADER_RULE
            ),
            None => indicator_spaced.to_string(),
        },

        AnnotatedLine::HunkHeader { file_idx, hunk_idx } => {
            let text = app
                .diff_files
                .get(*file_idx)
                .and_then(|f| f.hunks.get(*hunk_idx))
                .map(|h| {
                    diff_view::hunk_header_text_and_style(
                        &app.theme,
                        h,
                        app.is_hunk_reviewed(*file_idx, *hunk_idx),
                    )
                    .0
                })
                .unwrap_or_default();
            format!("{indicator_spaced}{text}")
        }

        AnnotatedLine::Expander { gap_id, direction } => {
            // Mirror the renderer's `remaining` computation at the call site;
            // the annotation itself doesn't carry it.
            let remaining = match app.gap_size(gap_id) {
                Some(gap) => {
                    let top_len = app.expanded_top.get(gap_id).map_or(0, |v| v.len());
                    let bot_len = app.expanded_bottom.get(gap_id).map_or(0, |v| v.len());
                    (gap as usize).saturating_sub(top_len + bot_len)
                }
                None => 1,
            };
            format!(
                "{indicator_spaced}{}",
                diff_view::expander_body_text(*direction, remaining)
            )
        }

        AnnotatedLine::HiddenLines { count, .. } => {
            format!(
                "{indicator_spaced}{}",
                diff_view::hidden_lines_body_text(*count)
            )
        }

        AnnotatedLine::ExpandedContext { gap_id, line_idx } => {
            // Unified branch; SBS is handled by the outer match.
            let dl = app.get_expanded_line(gap_id, *line_idx);
            let (lineno, content) = match dl {
                Some(dl) => (
                    diff_view::expanded_context_lineno_field(
                        dl,
                        lw,
                        app.relative_line_numbers,
                        idx,
                        app.diff_state.cursor_line,
                    ),
                    wrap_prefix(
                        &dl.content,
                        app.diff_state.viewport_width,
                        app.diff_state.viewport_height,
                    ),
                ),
                None => (" ".repeat(lw + 1), ""),
            };
            format!("{indicator}{lineno}  {content}")
        }

        AnnotatedLine::DiffLine {
            file_idx,
            hunk_idx,
            line_idx,
            ..
        } => {
            let dl = app
                .diff_files
                .get(*file_idx)
                .and_then(|f| f.hunks.get(*hunk_idx))
                .and_then(|h| h.lines.get(*line_idx));
            match dl {
                Some(dl) => {
                    let lineno = diff_view::line_number_cell(
                        diff_view::unified_display_lineno(
                            dl,
                            app.relative_line_numbers,
                            idx,
                            app.diff_state.cursor_line,
                            app.diff_files[*file_idx].is_commit_message,
                        ),
                        lw,
                        diff_view::stage_cell(dl),
                    );
                    let prefix = diff_view::unified_line_origin_marker(dl);
                    let content = wrap_prefix(
                        &dl.content,
                        app.diff_state.viewport_width,
                        app.diff_state.viewport_height,
                    );
                    format!("{indicator}{lineno}{prefix} {content}")
                }
                None => format!("{indicator}{}", " ".repeat(lw + 1)),
            }
        }

        // Defensive: SBS annotation seen while in Unified mode. The renderer
        // wouldn't emit this; concatenate both sides at full width as a best
        // effort so we still return a sensible row count.
        AnnotatedLine::SideBySideLine {
            file_idx,
            hunk_idx,
            del_line_idx,
            add_line_idx,
            ..
        } => {
            let (l, r) = sbs_row_contents(app, *file_idx, *hunk_idx, *del_line_idx, *add_line_idx);
            format!("{indicator}{l} {r}")
        }

        AnnotatedLine::ReviewedBanner { .. } => {
            format!("{indicator}{}", diff_view::REVIEWED_BANNER_TEXT)
        }

        AnnotatedLine::BinaryOrEmpty { file_idx } => {
            let text = app
                .diff_files
                .get(*file_idx)
                .map(diff_view::binary_or_empty_label)
                .unwrap_or("");
            format!("{indicator_spaced}{text}")
        }

        AnnotatedLine::Spacing => {
            // The SBS renderer always emits a bare-indicator spacing row;
            // only unified single-file view emits the `↓ next-file` hint.
            if app.diff_view_mode == DiffViewMode::Unified
                && app.is_single_file_view
                && let Some(path) = diff_view::next_visible_file_path(app)
            {
                format!(
                    "{indicator}{}",
                    diff_view::spacing_next_file_hint_text(
                        &path,
                        app.supports_keyboard_enhancement
                    )
                )
            } else {
                indicator.to_string()
            }
        }

        // Comment-ish rows are pre-wrapped and handled by the outer match.
        AnnotatedLine::ReviewComment { .. }
        | AnnotatedLine::RemoteReviewSummaryLine { .. }
        | AnnotatedLine::FileComment { .. }
        | AnnotatedLine::LineComment { .. }
        | AnnotatedLine::IssueComment { .. }
        | AnnotatedLine::RemoteThreadLine { .. } => indicator.to_string(),
    }
}

#[cfg(test)]
mod tests {
    //! Parity: for every fully visible logical line after render, the visual
    //! row count derived from `diff_row_to_annotation` must match
    //! `annotation_row_height`. The fixture also asserts coverage across all
    //! annotation variants so future edits can't silently drop branches.
    use super::*;
    use crate::app::{
        App, DiffSource, DiffViewMode, ExpandDirection, GapId, InputMode, PullRequestDiffSource,
        SummaryCommentTarget,
    };
    use crate::error::Result as TuicrResult;
    use crate::error::TuicrError;
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewState, RemoteReviewSummary,
        RemoteReviewThread,
    };
    use crate::forge::traits::{ForgeRepository, PrSessionKey};
    use crate::model::{
        Comment, CommentType, DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin, LineSide,
        ReviewSession, SessionDiffSource,
    };
    use crate::syntax::SyntaxHighlighter;
    use crate::theme::Theme;
    use crate::vcs::traits::{VcsBackend, VcsChangeStatus, VcsInfo, VcsType};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
    use std::path::{Path, PathBuf};

    struct StubVcs {
        info: VcsInfo,
    }
    impl VcsBackend for StubVcs {
        fn info(&self) -> &VcsInfo {
            &self.info
        }
        fn get_working_tree_diff(
            &self,
            _highlighter: &SyntaxHighlighter,
        ) -> TuicrResult<Vec<DiffFile>> {
            Err(TuicrError::NoChanges)
        }
        fn fetch_context_lines(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
            start_line: u32,
            end_line: u32,
        ) -> TuicrResult<Vec<DiffLine>> {
            // Synthetic context so `expand_gap` can populate ExpandedContext
            // annotations in tests.
            Ok((start_line..=end_line)
                .map(|n| DiffLine {
                    origin: LineOrigin::Context,
                    content: format!("ctx line {n} {}", "c".repeat(70)),
                    old_lineno: Some(n),
                    new_lineno: Some(n),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                })
                .collect())
        }
        fn get_change_status(&self) -> TuicrResult<VcsChangeStatus> {
            Ok(VcsChangeStatus {
                staged: false,
                unstaged: false,
            })
        }
        fn file_line_count(
            &self,
            _file_path: &Path,
            _file_status: FileStatus,
            _ref_commit: Option<&str>,
        ) -> TuicrResult<u32> {
            // Non-zero so EOF gaps and top-of-file gaps get expander/hidden
            // annotations built.
            Ok(500)
        }
    }

    fn code_file() -> DiffFile {
        let long_left = "L".repeat(140);
        let long_right = "R".repeat(90);
        // Hunk 1 starts at line 30 (gap-of-29 before it → HiddenLines + Expander(Up)).
        // Hunk 2 starts at line 100 (gap of ~66 between hunks → Expander(Down) +
        // HiddenLines + Expander(Up)).
        let hunk1 = DiffHunk {
            header: "@@ -30,2 +30,3 @@ fn foo".to_string(),
            lines: vec![
                DiffLine {
                    origin: LineOrigin::Context,
                    content: "context short".to_string(),
                    old_lineno: Some(30),
                    new_lineno: Some(30),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
                DiffLine {
                    origin: LineOrigin::Deletion,
                    content: long_left,
                    old_lineno: Some(31),
                    new_lineno: None,
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
                DiffLine {
                    origin: LineOrigin::Addition,
                    content: long_right,
                    old_lineno: None,
                    new_lineno: Some(31),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
                DiffLine {
                    origin: LineOrigin::Addition,
                    content: "y".to_string(),
                    old_lineno: None,
                    new_lineno: Some(32),
                    raw_content: None,
                    highlighted_spans: None,
                    stage: None,
                },
            ],
            old_start: 30,
            old_count: 2,
            new_start: 30,
            new_count: 3,
        };
        let hunk2 = DiffHunk {
            header: "@@ -100,1 +100,1 @@ fn bar".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Context,
                content: "tail".to_string(),
                old_lineno: Some(100),
                new_lineno: Some(100),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 100,
            old_count: 1,
            new_start: 100,
            new_count: 1,
        };
        let hunks = vec![hunk1, hunk2];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("src/lib.rs")),
            new_path: Some(PathBuf::from("src/lib.rs")),
            status: FileStatus::Modified,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash,
        }
    }

    fn binary_file() -> DiffFile {
        DiffFile {
            is_unavailable: false,
            old_path: Some(PathBuf::from("assets/logo.png")),
            new_path: Some(PathBuf::from("assets/logo.png")),
            status: FileStatus::Modified,
            hunks: Vec::new(),
            is_binary: true,
            is_too_large: false,
            is_commit_message: false,
            content_hash: 0,
        }
    }

    fn make_app() -> App {
        let repo = ForgeRepository::github("github.com", "test", "tuicr");
        let pr = PullRequestDiffSource {
            key: PrSessionKey::new(repo, 1, "headsha".to_string()),
            base_sha: "base".to_string(),
            title: "t".to_string(),
            url: "u".to_string(),
            head_ref_name: "feat".to_string(),
            base_ref_name: "main".to_string(),
            state: "OPEN".to_string(),
            closed: false,
            merged: false,
        };
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("forge:github.com/test/tuicr"),
            head_commit: "headsha".to_string(),
            branch_name: Some("feat".to_string()),
            vcs_type: VcsType::File,
        };
        let mut session = ReviewSession::new(
            vcs_info.root_path.clone(),
            "headsha".to_string(),
            Some("feat".to_string()),
            SessionDiffSource::PullRequest,
        );
        session.pr_session_key = Some(pr.key.clone());
        let mut app = App::build(
            Box::new(StubVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            vec![code_file(), binary_file()],
            session,
            DiffSource::PullRequest(Box::new(pr)),
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build app");
        let path = PathBuf::from("src/lib.rs");
        let review = app.session.get_file_mut(&path).expect("file registered");
        review.add_line_comment(
            31,
            Comment::new(
                "this line is important".to_string(),
                CommentType::from_id("note"),
                Some(LineSide::New),
            ),
        );
        review.add_file_comment(Comment::new(
            "overall the file looks good".to_string(),
            CommentType::from_id("praise"),
            None,
        ));
        app.forge_review_summaries = vec![RemoteReviewSummary {
            id: "summary-1".to_string(),
            author: Some("reviewer".to_string()),
            body: "a long review summary ".repeat(12),
            state: RemoteReviewState::ChangesRequested,
            created_at: None,
            url: "https://example.com/review".to_string(),
        }];
        app.forge_review_threads = vec![RemoteReviewThread {
            id: "thread-1".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(31),
            side: RemoteCommentSide::Right,
            is_resolved: false,
            is_outdated: false,
            comments: vec![RemoteReviewComment {
                id: "comment-1".to_string(),
                author: Some("reviewer".to_string()),
                body: "a long inline review comment ".repeat(12),
                url: "https://example.com/comment".to_string(),
                ..Default::default()
            }],
        }];
        // `sort_files_by_directory` reorders diff_files by parent directory,
        // so `assets/logo.png` lands before `src/lib.rs`; find the code file
        // by path rather than assuming its post-sort index.
        let code_idx = app
            .diff_files
            .iter()
            .position(|f| f.display_path().as_path() == Path::new("src/lib.rs"))
            .expect("code file present");
        // Partially expand the gap between hunk 1 and hunk 2 so we get both
        // an Expander row and ExpandedContext rows.
        app.expand_gap(
            GapId {
                file_idx: code_idx,
                hunk_idx: 1,
            },
            ExpandDirection::Down,
            Some(2),
        )
        .expect("expand gap");
        app
    }

    fn commit_message_file(lines: &[&str]) -> DiffFile {
        let lines: Vec<DiffLine> = lines
            .iter()
            .enumerate()
            .map(|(i, line)| DiffLine {
                origin: LineOrigin::Context,
                content: (*line).to_string(),
                old_lineno: None,
                new_lineno: Some(i as u32 + 1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        let new_count = lines.len() as u32;
        let hunks = vec![DiffHunk {
            header: String::new(),
            lines,
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count,
        }];
        let content_hash = DiffFile::compute_content_hash(&hunks);
        DiffFile {
            old_path: None,
            new_path: Some(PathBuf::from("Commit Message (abc1234)")),
            status: FileStatus::Added,
            hunks,
            is_binary: false,
            is_too_large: false,
            is_unavailable: false,
            is_commit_message: true,
            content_hash,
        }
    }

    /// Side-by-side draws commit-message prose full width, so its wrapped
    /// height must be measured at the viewport width, not a diff column's.
    #[test]
    fn should_measure_side_by_side_commit_message_rows_at_full_width() {
        let mut app = make_app();
        let prose = format!("Summary {}", "word ".repeat(40));
        app.diff_files
            .insert(0, commit_message_file(&[&prose, &prose, "short"]));
        app.set_diff_wrap(true);
        render_diff(&mut app, DiffViewMode::SideBySide, 100, 400);
        assert_parity(&app);
        let commit_rows: Vec<usize> = app
            .line_annotations
            .iter()
            .enumerate()
            .filter(|(_, a)| matches!(a, AnnotatedLine::SideBySideLine { file_idx: 0, .. }))
            .map(|(idx, _)| annotation_row_height(&app, idx))
            .collect();
        assert_eq!(commit_rows, vec![3, 3, 1]);
    }

    fn render_diff(app: &mut App, mode: DiffViewMode, w: u16, h: u16) {
        app.diff_view_mode = mode;
        app.rebuild_annotations();
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| match mode {
                DiffViewMode::Unified => {
                    crate::ui::diff_unified::render_unified_diff(frame, app, Rect::new(0, 0, w, h));
                }
                DiffViewMode::SideBySide => {
                    crate::ui::diff_side_by_side::render_side_by_side_diff(
                        frame,
                        app,
                        Rect::new(0, 0, w, h),
                    );
                }
            })
            .expect("draw");
    }

    /// Group consecutive identical annotation indices in `diff_row_to_annotation`
    /// into (annotation_idx, visible_row_count) pairs. Skips the final group
    /// because the renderer may have truncated it at the viewport bottom.
    fn observed_heights(app: &App) -> Vec<(usize, usize)> {
        let map = &app.diff_row_to_annotation;
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for &ann in map {
            match groups.last_mut() {
                Some(g) if g.0 == ann => g.1 += 1,
                _ => groups.push((ann, 1)),
            }
        }
        if !groups.is_empty() {
            groups.pop();
        }
        groups
    }

    fn assert_parity(app: &App) {
        let obs = observed_heights(app);
        assert!(
            !obs.is_empty(),
            "no fully visible annotations captured; increase viewport height"
        );
        for (ann_idx, observed) in obs {
            let computed = annotation_row_height(app, ann_idx);
            assert_eq!(
                observed,
                computed,
                "annotation {ann_idx} ({:?}): renderer produced {observed} rows, helper computed {computed}",
                app.line_annotations.get(ann_idx)
            );
        }
    }

    /// Bin an annotation into one of the coverage buckets. Returns `None` for
    /// variants we don't require the fixture to exercise.
    fn variant_bucket(ann: &AnnotatedLine) -> Option<&'static str> {
        match ann {
            AnnotatedLine::FileHeader { .. } => Some("FileHeader"),
            AnnotatedLine::HunkHeader { .. } => Some("HunkHeader"),
            AnnotatedLine::DiffLine { .. } => Some("DiffLine"),
            AnnotatedLine::SideBySideLine { .. } => Some("SideBySideLine"),
            AnnotatedLine::Expander { .. } => Some("Expander"),
            AnnotatedLine::HiddenLines { .. } => Some("HiddenLines"),
            AnnotatedLine::ExpandedContext { .. } => Some("ExpandedContext"),
            AnnotatedLine::RemoteReviewSummaryLine { .. } => Some("RemoteReviewSummaryLine"),
            AnnotatedLine::LineComment { .. } => Some("LineComment"),
            AnnotatedLine::FileComment { .. } => Some("FileComment"),
            AnnotatedLine::RemoteThreadLine { .. } => Some("RemoteThreadLine"),
            AnnotatedLine::Spacing => Some("Spacing"),
            AnnotatedLine::BinaryOrEmpty { .. } => Some("BinaryOrEmpty"),
            AnnotatedLine::ReviewedBanner { .. } => Some("ReviewedBanner"),
            _ => None,
        }
    }

    fn assert_coverage(app: &App, mode: DiffViewMode) {
        use std::collections::BTreeSet;
        // Derive coverage from the parity-verified set (i.e. the same
        // groups `assert_parity` iterates over) so every counted variant
        // is guaranteed to have been height-checked. The final possibly-
        // truncated group that `observed_heights` drops is excluded here
        // for the same reason.
        let mut seen: BTreeSet<&'static str> = BTreeSet::new();
        for (ann_idx, _) in observed_heights(app) {
            if let Some(a) = app.line_annotations.get(ann_idx)
                && let Some(bucket) = variant_bucket(a)
            {
                seen.insert(bucket);
            }
        }
        let mut required: BTreeSet<&'static str> = [
            "FileHeader",
            "HunkHeader",
            "Expander",
            "HiddenLines",
            "ExpandedContext",
            "RemoteReviewSummaryLine",
            "LineComment",
            "FileComment",
            "RemoteThreadLine",
            "Spacing",
            "BinaryOrEmpty",
        ]
        .into_iter()
        .collect();
        required.insert(match mode {
            DiffViewMode::Unified => "DiffLine",
            DiffViewMode::SideBySide => "SideBySideLine",
        });
        let missing: Vec<_> = required.difference(&seen).copied().collect();
        assert!(
            missing.is_empty(),
            "parity fixture missing coverage for: {missing:?} (mode {mode:?}); saw {seen:?}"
        );
    }

    fn assert_remote_rows_wrap(app: &App) {
        for label in ["summary", "thread"] {
            let wrapped = app
                .line_annotations
                .iter()
                .enumerate()
                .filter(|(_, annotation)| match label {
                    "summary" => {
                        matches!(annotation, AnnotatedLine::RemoteReviewSummaryLine { .. })
                    }
                    "thread" => matches!(annotation, AnnotatedLine::RemoteThreadLine { .. }),
                    _ => false,
                })
                .any(|(idx, _)| annotation_row_height(app, idx) > 1);
            assert!(wrapped, "expected at least one remote {label} row to wrap");
        }
    }

    fn eof_gap_app(mode: DiffViewMode, bottom: bool) -> (App, GapId) {
        let mut app = make_app();
        let idx = app.diff_files.iter().position(|f| !f.is_binary).unwrap();
        let eof = GapId {
            file_idx: idx,
            hunk_idx: app.diff_files[idx].hunks.len(),
        };
        let expanded: Vec<DiffLine> = (101..10101)
            .map(|n| DiffLine {
                origin: LineOrigin::Context,
                content: format!("EOF ctx {n} {}", "x".repeat(100)),
                old_lineno: Some(n),
                new_lineno: Some(n),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            })
            .collect();
        app.file_line_count_cache.insert(idx, 10101);
        if bottom {
            app.expanded_bottom.insert(eof.clone(), expanded);
        } else {
            app.expanded_top.insert(eof.clone(), expanded);
        }
        app.diff_view_mode = mode;
        (app, eof)
    }

    fn expanded_rows_built(app: &mut App, mode: DiffViewMode, height: u16) -> usize {
        crate::ui::diff_view::EXPANDED_ROWS_BUILT.with(|v| v.set(0));
        render_diff(app, mode, 60, height);
        crate::ui::diff_view::EXPANDED_ROWS_BUILT.with(|v| v.get())
    }

    /// Both renderers must build only viewport rows of a huge EOF expansion,
    /// from either the top (`↓`) or bottom (`↑`) run, and keep row parity.
    #[test]
    fn should_cull_offscreen_eof_expansion_in_both_renderers() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            for bottom in [false, true] {
                let (mut app, eof) = eof_gap_app(mode, bottom);
                app.rebuild_annotations();
                let first = app
                    .line_annotations
                    .iter()
                    .position(|a| {
                        matches!(a, AnnotatedLine::ExpandedContext { gap_id, .. } if *gap_id == eof)
                    })
                    .expect("EOF expansion annotations");
                for wrap in [false, true] {
                    app.set_diff_wrap(wrap);
                    for delta in [0, 5000, 9990] {
                        app.diff_state.scroll_offset = first + delta;
                        let built = expanded_rows_built(&mut app, mode, 24);
                        let ctx = format!("{mode:?} bottom={bottom} wrap={wrap} delta={delta}");
                        assert!(built > 0, "viewport shows expanded rows: {ctx}");
                        assert!(
                            built <= app.diff_state.viewport_height,
                            "built {built} offscreen EOF rows: {ctx}"
                        );
                        assert_parity(&app);
                    }
                }
            }
        }
    }

    /// The renderers must honour `App::eof_gap_enabled`: sources without an
    /// EOF gap draw no expanded rows even if stale expansions are cached.
    #[test]
    fn should_not_render_eof_expansion_when_eof_gap_is_disabled() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let (mut app, eof) = eof_gap_app(mode, false);
            app.diff_source = DiffSource::Staged;
            assert!(!app.eof_gap_enabled());
            // Tall enough that any rendered EOF row would be visible.
            let with_stale = expanded_rows_built(&mut app, mode, 400);
            app.expanded_top.remove(&eof);
            let without = expanded_rows_built(&mut app, mode, 400);
            assert_eq!(with_stale, without, "{mode:?}");
        }
    }

    /// The unified gutter cell is built once (`line_number_cell`), so the row
    /// text measured for wrapping carries the same stage marker the renderer
    /// draws, under absolute and relative numbering.
    #[test]
    fn should_measure_unified_rows_with_the_rendered_stage_marker() {
        use crate::model::StageState;
        for relative in [false, true] {
            let mut app = make_app();
            let code_idx = app
                .diff_files
                .iter()
                .position(|f| f.display_path().as_path() == Path::new("src/lib.rs"))
                .expect("code file present");
            for line in app.diff_files[code_idx]
                .hunks
                .iter_mut()
                .flat_map(|hunk| hunk.lines.iter_mut())
            {
                line.stage = match line.origin {
                    LineOrigin::Deletion => Some(StageState::Staged),
                    LineOrigin::Addition => Some(StageState::Unstaged),
                    LineOrigin::Context => None,
                };
            }
            // A comment box's connector is drawn over the gutter of its line;
            // drop the fixture's line-31 threads to compare plain rows.
            app.forge_review_threads.clear();
            app.session
                .get_file_mut(&PathBuf::from("src/lib.rs"))
                .expect("file registered")
                .line_comments
                .clear();
            app.relative_line_numbers = relative;
            app.diff_view_mode = DiffViewMode::Unified;
            app.rebuild_annotations();

            let (w, h) = (240, 60);
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| {
                    crate::ui::diff_unified::render_unified_diff(
                        frame,
                        &mut app,
                        Rect::new(0, 0, w, h),
                    );
                })
                .expect("draw");
            let buffer = terminal.backend().buffer();
            let rows: Vec<String> = (0..h)
                .map(|y| (0..w).map(|x| buffer[(x, y)].symbol()).collect())
                .collect();

            let mut checked = 0;
            for (idx, annotation) in app.line_annotations.iter().enumerate() {
                let AnnotatedLine::DiffLine {
                    file_idx,
                    hunk_idx,
                    line_idx,
                    ..
                } = annotation
                else {
                    continue;
                };
                let dl = &app.diff_files[*file_idx].hunks[*hunk_idx].lines[*line_idx];
                if *file_idx != code_idx || dl.origin == LineOrigin::Context {
                    continue;
                }
                let marker = match dl.origin {
                    LineOrigin::Deletion => '●',
                    _ => '○',
                };
                let measured = full_row_text(&app, idx, annotation);
                assert!(
                    measured.contains(&format!("{marker}▌ ")),
                    "relative={relative}: {measured:?}"
                );
                assert!(
                    rows.iter().any(|row| row.contains(measured.trim_end())),
                    "relative={relative}: measured {measured:?} not rendered in {rows:#?}"
                );
                checked += 1;
            }
            assert_eq!(checked, 3, "relative={relative}");
        }
    }

    // ---- shared review-level section (`append_review_comments_section`) ----

    fn row_text(line: &ratatui::text::Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn review_comment(text: &str, author: &str) -> Comment {
        let mut c = Comment::new(text.to_string(), CommentType::from_id("note"), None);
        c.author = author.to_string();
        c
    }

    fn general_thread(body: &str) -> RemoteReviewThread {
        RemoteReviewThread {
            id: format!("general-{body}"),
            path: String::new(),
            line: None,
            side: RemoteCommentSide::Right,
            is_resolved: false,
            is_outdated: false,
            comments: vec![RemoteReviewComment {
                id: format!("c-{body}"),
                author: Some("reviewer".to_string()),
                body: body.to_string(),
                url: "https://example.com/c".to_string(),
                ..Default::default()
            }],
        }
    }

    fn build_section(
        app: &App,
        cursor: usize,
        visible: (usize, usize),
    ) -> (Vec<String>, crate::ui::diff_view::ReviewSectionState) {
        let mut lines = Vec::new();
        let mut line_idx = 0;
        let state = crate::ui::diff_view::append_review_comments_section(
            app,
            &mut lines,
            &mut line_idx,
            cursor,
            60,
            visible,
        );
        assert_eq!(lines.len(), line_idx, "line_idx tracks rows");
        (lines.iter().map(row_text).collect(), state)
    }

    fn section_app() -> App {
        let mut app = make_app();
        app.forge_review_summaries.clear();
        app.forge_review_threads.clear();
        app
    }

    #[test]
    fn should_render_review_section_header_summaries_and_gutter() {
        let mut app = make_app();
        app.session
            .review_comments
            .push(review_comment("mine", &app.username.clone()));
        // cursor on row 0: the header gets the spaced `▶ ` marker
        let (rows, _) = build_section(&app, 0, (0, 1000));
        assert!(
            rows[0].starts_with("▶ ═══ Review Comments"),
            "{:?}",
            rows[0]
        );
        assert!(rows.iter().any(|r| r.contains("a long review summary")));
        // cursor elsewhere: spaced blank gutter on the header, one-column on rows
        let (rows, _) = build_section(&app, 5, (0, 1000));
        assert!(
            rows[0].starts_with("  ═══ Review Comments"),
            "{:?}",
            rows[0]
        );
        assert!(rows[1].starts_with(' '), "{:?}", rows[1]);
        let (rows, _) = build_section(&app, 1, (0, 1000));
        assert!(rows[1].starts_with('▶'), "{:?}", rows[1]);
        // single-file view drops the header banner
        app.is_single_file_view = true;
        let (rows, _) = build_section(&app, 99, (0, 1000));
        assert!(!rows.iter().any(|r| r.contains("Review Comments")));
        // no summaries -> nothing rendered
        let (rows, _) = build_section(&section_app(), 0, (0, 1000));
        assert!(rows.is_empty());
    }

    #[test]
    fn should_tint_only_foreign_review_comments_and_use_panel_width() {
        let mut app = section_app();
        app.session
            .review_comments
            .push(review_comment("mine", &app.username.clone()));
        app.session
            .review_comments
            .push(review_comment("theirs", "bob-the-author"));
        let (rows, _) = build_section(&app, 99, (0, 1000));
        let mine = rows.iter().position(|r| r.contains("mine")).unwrap();
        let theirs = rows.iter().position(|r| r.contains("theirs")).unwrap();
        let tinted: Vec<usize> = (0..rows.len())
            .filter(|&i| rows[i].contains("bob-the-author"))
            .collect();
        assert_eq!(tinted.len(), 1, "only the foreign box names its author");
        assert!(mine < tinted[0] && tinted[0] < theirs);
        // box width is panel_width - 1 (+1 gutter column) on every row
        let expected = crate::ui::comment_panel::format_comment_lines(
            &app.theme,
            crate::ui::diff_view::comment_type_presentation(&app, &CommentType::from_id("note")),
            "mine",
            None,
            59,
            None,
        );
        assert_eq!(
            rows[mine - 1].chars().count(),
            row_text(&expected[0]).chars().count() + 1
        );
    }

    #[test]
    fn should_blank_offscreen_review_comment_boxes_but_keep_row_count() {
        let mut app = section_app();
        app.session
            .review_comments
            .push(review_comment("hello-box", "me"));
        let (shown, _) = build_section(&app, 99, (0, 1000));
        let (culled, _) = build_section(&app, 99, (500, 600));
        assert!(shown.iter().any(|r| r.contains("hello-box")));
        assert_eq!(shown.len(), culled.len());
        // row 0 is the header banner; the comment box rows after it are blank
        assert!(culled[1..].iter().all(|r| r.is_empty()));
    }

    #[test]
    fn should_render_general_threads_only_when_visible_and_without_anchor() {
        let mut app = section_app();
        app.forge_review_threads = vec![general_thread("general-note-body")];
        let mut anchored = general_thread("anchored-body");
        anchored.line = Some(3);
        app.forge_review_threads.push(anchored);
        let (rows, _) = build_section(&app, 99, (0, 1000));
        assert!(rows.iter().any(|r| r.contains("general-note-body")));
        assert!(!rows.iter().any(|r| r.contains("anchored-body")));
        app.session.remote_comments_visibility =
            crate::forge::remote_comments::PrCommentsVisibility::Hide;
        let (rows, _) = build_section(&app, 99, (0, 1000));
        assert!(rows.is_empty());
    }

    fn section_lines(app: &App) -> Vec<ratatui::text::Line<'static>> {
        let mut lines = Vec::new();
        let mut line_idx = 0;
        crate::ui::diff_view::append_review_comments_section(
            app,
            &mut lines,
            &mut line_idx,
            99,
            60,
            (0, 1000),
        );
        lines
    }

    #[test]
    fn should_mute_only_inactive_general_threads_by_visibility() {
        use crate::forge::remote_comments::PrCommentsVisibility::{All, Unresolved};
        let mut app = section_app();
        let mut resolved = general_thread("resolved-body");
        resolved.is_resolved = true;
        app.forge_review_threads = vec![general_thread("active-body"), resolved];
        let badge_fg = |app: &App, needle: &str| {
            let lines = section_lines(app);
            let i = lines
                .iter()
                .position(|l| row_text(l).contains(needle))
                .unwrap_or_else(|| panic!("{needle} missing"));
            // the badge header row sits above the first body row of the thread
            let header = (0..i)
                .rev()
                .find(|&j| row_text(&lines[j]).contains("[github @"))
                .unwrap();
            lines[header].spans[1].style.fg
        };
        app.session.remote_comments_visibility = All;
        let active = badge_fg(&app, "active-body");
        let muted = badge_fg(&app, "resolved-body");
        assert_eq!(active, Some(app.theme.diff_hunk_header));
        assert_eq!(muted, Some(app.theme.fg_dim));
        // Unresolved hides the resolved thread entirely, keeps the active one
        app.session.remote_comments_visibility = Unresolved;
        let rows: Vec<String> = section_lines(&app).iter().map(row_text).collect();
        assert!(rows.iter().any(|r| r.contains("active-body")));
        assert!(!rows.iter().any(|r| r.contains("resolved-body")));
        assert_eq!(badge_fg(&app, "active-body"), active);
    }

    #[test]
    fn should_label_remote_rows_with_the_forge_kind() {
        let mut app = section_app();
        app.forge_review_threads = vec![general_thread("thread-body")];
        app.forge_review_summaries = make_app().forge_review_summaries;
        assert!(!app.forge_review_summaries.is_empty());
        let rows: Vec<String> = section_lines(&app).iter().map(row_text).collect();
        let badges: Vec<&String> = rows.iter().filter(|r| r.contains(" @")).collect();
        assert!(badges.len() >= 2);
        assert!(badges.iter().all(|r| r.contains("[github @")), "{badges:?}");
        // outside PR mode there is no forge kind: generic label
        app.diff_source = DiffSource::Staged;
        let rows: Vec<String> = section_lines(&app).iter().map(row_text).collect();
        assert!(rows.iter().any(|r| r.contains("[forge @")));
        assert!(!rows.iter().any(|r| r.contains("[github @")));
    }

    #[test]
    fn should_show_comment_vim_mode_label_in_review_input_box() {
        let mut app = section_app();
        app.input_mode = InputMode::Comment;
        app.comment_is_review_level = true;
        app.comment_vim_enabled = true;
        app.comment_buffer = "draft".to_string();
        app.comment_cursor = 5;
        assert!(app.comment_vim_mode_label().is_some());
        let with = build_section(&app, 99, (0, 1000)).0;
        assert!(with.iter().any(|r| r.contains("INSERT")), "{with:?}");
        app.comment_vim_enabled = false;
        let without = build_section(&app, 99, (0, 1000)).0;
        assert!(!without.iter().any(|r| r.contains("INSERT")));
    }

    #[test]
    fn should_place_new_review_comment_input_box_and_report_geometry() {
        let mut app = section_app();
        app.session
            .review_comments
            .push(review_comment("existing", "me"));
        app.input_mode = InputMode::Comment;
        app.comment_is_review_level = true;
        app.comment_buffer = "draft".to_string();
        app.comment_cursor = 5;
        let (before, _) = {
            let mut quiet = section_app();
            quiet
                .session
                .review_comments
                .push(review_comment("existing", "me"));
            build_section(&quiet, 99, (0, 1000))
        };
        let (rows, st) = build_section(&app, 99, (0, 1000));
        let start = before.len();
        let input_rows = rows.len() - start;
        assert!(input_rows >= 3);
        let (expected, info) = crate::ui::comment_panel::format_comment_input_lines(
            &app.theme,
            crate::ui::diff_view::comment_type_presentation(&app, &app.comment_type),
            "draft",
            5,
            None,
            false,
            59,
            None,
            app.supports_keyboard_enhancement,
        );
        for (got, want) in rows[start..].iter().zip(&expected) {
            assert_eq!(got.trim_start(), row_text(want).trim_start());
        }
        assert_eq!(st.cursor_logical_line, Some(start + info.line_offset));
        assert_eq!(st.cursor_column, 1 + info.column);
        assert_eq!(st.input_box_range, Some((start, start + input_rows - 1)));
        assert_eq!(st.annotation_offset, Some((start, input_rows, 0)));
    }

    #[test]
    fn should_replace_the_edited_review_comment_with_an_editing_box() {
        let mut app = section_app();
        let first = review_comment("first-body", "me");
        let second = review_comment("second-body", "me");
        app.editing_comment_id = Some(first.id.clone());
        app.session.review_comments.push(first.clone());
        app.session.review_comments.push(second);
        app.input_mode = InputMode::Comment;
        app.comment_is_review_level = true;
        app.comment_buffer = "edited".to_string();
        app.comment_cursor = 6;
        let (rows, st) = build_section(&app, 99, (0, 1000));
        // second comment still shown normally; first replaced by editor
        assert!(rows.iter().any(|r| r.contains("second-body")));
        assert!(!rows.iter().any(|r| r.contains("first-body")));
        assert!(rows.iter().any(|r| r.contains("edited")));
        let (expected, info) = crate::ui::comment_panel::format_comment_input_lines(
            &app.theme,
            crate::ui::diff_view::comment_type_presentation(&app, &app.comment_type),
            "edited",
            6,
            None,
            true,
            59,
            None,
            app.supports_keyboard_enhancement,
        );
        assert_eq!(
            rows[1..=expected.len()]
                .iter()
                .map(|r| r.trim_start())
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|r| row_text(r))
                .collect::<Vec<_>>()
                .iter()
                .map(|r| r.trim_start())
                .collect::<Vec<_>>()
        );
        let replaced = App::comment_display_lines(&first, 60);
        assert_eq!(st.annotation_offset, Some((1, expected.len(), replaced)));
        assert_eq!(st.cursor_logical_line, Some(1 + info.line_offset));
        assert_eq!(st.cursor_column, 1 + info.column);
        assert_eq!(st.input_box_range, Some((1, expected.len())));
        // an editing id with no matching comment must not add a new-comment box
        // (the edited comment is rendered, so no extra input rows follow)
        assert_eq!(
            rows.len(),
            1 + expected.len() + App::comment_display_lines(&app.session.review_comments[1], 60)
        );
    }

    #[test]
    fn should_not_open_review_input_outside_review_level_comment_mode() {
        for (mode, review_level) in [(InputMode::Comment, false), (InputMode::Normal, true)] {
            let mut app = section_app();
            app.session
                .review_comments
                .push(review_comment("existing", "me"));
            app.editing_comment_id = Some("stale".to_string());
            app.input_mode = mode;
            app.comment_is_review_level = review_level;
            app.comment_buffer = "draft".to_string();
            let (rows, st) = build_section(&app, 99, (0, 1000));
            assert!(!rows.iter().any(|r| r.contains("draft")), "{mode:?}");
            assert!(rows.iter().any(|r| r.contains("existing")), "{mode:?}");
            assert_eq!(st.annotation_offset, None);
            // and with no editing id the same state shows no input either
            app.editing_comment_id = None;
            let (rows, st) = build_section(&app, 99, (0, 1000));
            assert!(!rows.iter().any(|r| r.contains("draft")), "{mode:?}");
            assert_eq!(st.input_box_range, None);
        }
    }

    #[test]
    fn should_not_open_new_review_input_while_a_comment_is_being_edited() {
        let mut app = section_app();
        let c = review_comment("body", "me");
        app.editing_comment_id = Some(c.id.clone());
        app.session.review_comments.push(c);
        app.input_mode = InputMode::Comment;
        app.comment_is_review_level = true;
        app.comment_buffer = "ed".to_string();
        let (_, st) = build_section(&app, 99, (0, 1000));
        // exactly one input box (the editor), reported with replaced rows
        assert!(matches!(st.annotation_offset, Some((1, _, replaced)) if replaced > 0));
    }

    /// Both renderers must hand the review section's cursor, scroll box and
    /// annotation geometry on to the frame.
    #[test]
    fn should_wire_review_section_geometry_into_both_renderers() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let mut app = section_app();
            for i in 0..12 {
                app.session
                    .review_comments
                    .push(review_comment(&format!("filler {i}"), "me"));
            }
            app.comment_is_file_level = false;
            app.input_mode = InputMode::Comment;
            app.comment_is_review_level = true;
            app.comment_buffer = "draft".to_string();
            app.comment_cursor = 5;
            app.set_diff_wrap(false);
            app.diff_state.scroll_offset = 0;
            render_diff(&mut app, mode, 60, 10);
            let (start, len, replaced) = app
                .comment_input_annotation_offset
                .unwrap_or_else(|| panic!("{mode:?}: annotation offset set"));
            assert_eq!(replaced, 0, "{mode:?}");
            assert!(len >= 3 && start > 10, "{mode:?}: {start} {len}");
            // box range scrolled the input into view
            let off = app.diff_state.scroll_offset;
            assert!(
                off + 10 > start + len - 1 && off <= start,
                "{mode:?}: scroll {off}"
            );
            // cursor column = gutter + info.column, row inside viewport
            let (col, row) = app.comment_cursor_screen_pos.expect("cursor pos");
            assert!(col >= 1 && row < 10, "{mode:?}: {col},{row}");
            let (_, info) = crate::ui::comment_panel::format_comment_input_lines(
                &app.theme,
                crate::ui::diff_view::comment_type_presentation(&app, &app.comment_type),
                "draft",
                5,
                None,
                false,
                59,
                None,
                app.supports_keyboard_enhancement,
            );
            let inner_x = app.diff_inner_area.unwrap().x;
            let inner_y = app.diff_inner_area.unwrap().y;
            assert_eq!(col, inner_x + 1 + info.column, "{mode:?}");
            assert_eq!(
                (row - inner_y) as usize,
                start + info.line_offset - off,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn parity_unified_with_wrap() {
        for wrap_style in [WrapStyle::Flow, WrapStyle::Gutter] {
            let mut app = make_app();
            app.wrap_style = wrap_style;
            app.set_diff_wrap(true);
            // Tall viewport so every logical line, including BinaryOrEmpty on the
            // second file, is fully visible and captured by `observed_heights`.
            render_diff(&mut app, DiffViewMode::Unified, 40, 200);
            assert_coverage(&app, DiffViewMode::Unified);
            assert_remote_rows_wrap(&app);
            assert_parity(&app);
        }
    }

    #[test]
    fn parity_unified_content_rows_at_narrow_widths() {
        for (relative, commit_message) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            for (expanded, wrap_style) in [
                (false, WrapStyle::Flow),
                (true, WrapStyle::Flow),
                (false, WrapStyle::Gutter),
                (true, WrapStyle::Gutter),
            ] {
                for active in [false, true] {
                    for width in 1..=10 {
                        let mut app = make_app();
                        app.diff_view_mode = DiffViewMode::Unified;
                        app.wrap_style = wrap_style;
                        app.relative_line_numbers = relative;
                        app.set_diff_wrap(true);
                        app.show_file_list = true;
                        for file in &mut app.diff_files {
                            if !file.is_binary {
                                file.is_commit_message = commit_message;
                            }
                        }
                        app.sync_viewport_width(width);
                        app.rebuild_annotations();
                        let idx = app
                            .line_annotations
                            .iter()
                            .position(|annotation| {
                                if expanded {
                                    matches!(annotation, AnnotatedLine::ExpandedContext { .. })
                                } else {
                                    matches!(annotation, AnnotatedLine::DiffLine { .. })
                                }
                            })
                            .expect("code annotation present");
                        app.diff_state.cursor_line = idx + usize::from(!active);
                        app.diff_state.scroll_offset = idx;
                        render_diff(&mut app, DiffViewMode::Unified, width as u16 + 2, 200);
                        let (observed_idx, observed) = observed_heights(&app)[0];
                        assert_eq!(observed_idx, idx);
                        assert_eq!(
                            annotation_row_height(&app, idx),
                            observed,
                            "width={width}, relative={relative}, commit_message={commit_message}, expanded={expanded}, active={active}, wrap_style={wrap_style:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn parity_side_by_side_with_wrap() {
        let mut app = make_app();
        app.set_diff_wrap(true);
        render_diff(&mut app, DiffViewMode::SideBySide, 60, 200);
        assert_coverage(&app, DiffViewMode::SideBySide);
        assert_remote_rows_wrap(&app);
        assert_parity(&app);
    }

    #[test]
    fn parity_unified_wrap_on_single_file_view_next_hint_wraps() {
        // Single-file view emits a `↓ <next-file-path>` hint on the
        // inter-file Spacing row. Pick a long path + narrow viewport so
        // the hint wraps, and assert parity still holds for that row.
        let mut app = make_app();
        app.set_diff_wrap(true);
        // Replace the second file with one whose display path is long
        // enough to wrap at the chosen viewport width.
        // Rename the file that follows the current one in sort order so
        // its display path is long enough to wrap at the chosen viewport
        // width, then focus the file just before it in single-file view
        // so the Spacing row after it renders the next-file hint.
        let long_name = format!("{}.txt", "a".repeat(120));
        let long_path = PathBuf::from("src").join(long_name);
        // In the parity fixture there are exactly two diff files; after
        // `sort_files_by_directory` the code file lands second, so focus
        // index 0 and rewrite index 1's path to be long.
        assert_eq!(app.diff_files.len(), 2);
        app.diff_files[1].old_path = Some(long_path.clone());
        app.diff_files[1].new_path = Some(long_path);
        app.diff_state.current_file_idx = 0;
        app.is_single_file_view = true;
        app.rebuild_annotations();
        render_diff(&mut app, DiffViewMode::Unified, 40, 400);

        // Locate the Spacing annotation and confirm it wrapped to > 1 row.
        // In single-file view Spacing is the very last logical line, which
        // `observed_heights` drops on principle, so count its visible rows
        // directly against the row-to-annotation map instead.
        let spacing_idx = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::Spacing))
            .expect("Spacing annotation present");
        let observed_spacing_rows = app
            .diff_row_to_annotation
            .iter()
            .filter(|&&idx| idx == spacing_idx)
            .count();
        let computed = annotation_row_height(&app, spacing_idx);
        assert!(
            computed > 1,
            "expected next-file hint to wrap, computed {computed} rows"
        );
        assert_eq!(
            observed_spacing_rows, computed,
            "Spacing parity: renderer produced {observed_spacing_rows} rows, helper computed {computed}"
        );
        assert_parity(&app);
    }

    #[test]
    fn parity_side_by_side_single_file_view_spacing_is_bare() {
        // SBS always emits a bare-indicator Spacing row, even in
        // single-file view. Use the same long next-file path as the
        // unified test to prove it does NOT wrap here.
        let mut app = make_app();
        app.set_diff_wrap(true);
        let long_name = format!("{}.txt", "a".repeat(120));
        let long_path = PathBuf::from("src").join(long_name);
        assert_eq!(app.diff_files.len(), 2);
        app.diff_files[1].old_path = Some(long_path.clone());
        app.diff_files[1].new_path = Some(long_path);
        app.diff_state.current_file_idx = 0;
        app.is_single_file_view = true;
        app.rebuild_annotations();
        render_diff(&mut app, DiffViewMode::SideBySide, 60, 400);

        let spacing_idx = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::Spacing))
            .expect("Spacing annotation present");
        let observed_spacing_rows = app
            .diff_row_to_annotation
            .iter()
            .filter(|&&idx| idx == spacing_idx)
            .count();
        assert_eq!(
            observed_spacing_rows, 1,
            "SBS Spacing row must stay 1 row even in single-file view"
        );
        assert_eq!(annotation_row_height(&app, spacing_idx), 1);
        assert_parity(&app);
    }

    #[test]
    fn parity_wrap_off_all_ones_across_modes() {
        // (mode, width): rendered at height 200 with wrap disabled.
        let rows: &[(DiffViewMode, u16)] =
            &[(DiffViewMode::Unified, 40), (DiffViewMode::SideBySide, 60)];
        for (mode, width) in rows {
            let mut app = make_app();
            app.set_diff_wrap(false);
            render_diff(&mut app, *mode, *width, 200);
            for (_, h) in observed_heights(&app) {
                assert_eq!(h, 1, "mode={mode:?} width={width}");
            }
            for i in 0..app.line_annotations.len() {
                assert_eq!(
                    annotation_row_height(&app, i),
                    1,
                    "mode={mode:?} width={width} i={i}"
                );
            }
        }
    }

    #[test]
    fn summary_jump_reveals_reviewed_comment_in_continuous_view_with_height_parity() {
        for (mode, width) in [(DiffViewMode::Unified, 40), (DiffViewMode::SideBySide, 60)] {
            let mut app = make_app();
            app.diff_view_mode = mode;
            app.set_diff_wrap(true);

            let path = PathBuf::from("src/lib.rs");
            let file_idx = app
                .diff_files
                .iter()
                .position(|file| file.display_path() == &path)
                .expect("commented file present");
            let hunk_key = app.diff_files[file_idx]
                .hunk_review_key(0)
                .expect("first hunk has review key");
            let comment_id = app.session.files[&path].line_comments[&31][0].id.clone();
            let review = app
                .session
                .get_file_mut(&path)
                .expect("commented file registered");
            review.mark_reviewed();
            review.reviewed_hunks.insert(hunk_key);

            // Begin where a normal focused reviewed file would be: the file
            // body is available, but the reviewed target hunk is folded.
            app.diff_state.current_file_idx = file_idx;
            app.is_single_file_view = true;
            app.input_mode = InputMode::Summary;
            app.rebuild_annotations();
            assert!(app.is_hunk_reviewed(file_idx, 0));
            assert!(app.line_annotations.iter().all(|annotation| !matches!(
                annotation,
                AnnotatedLine::LineComment {
                    file_idx: candidate_file,
                    line: 31,
                    side: LineSide::New,
                    comment_idx: 0,
                } if *candidate_file == file_idx
            )));

            assert!(app.jump_to_summary_comment(SummaryCommentTarget::Line {
                path: path.clone(),
                line: 31,
                side: LineSide::New,
                comment_id,
            }));

            assert_eq!(app.input_mode, InputMode::Normal);
            assert!(!app.is_single_file_view, "mode {mode:?}");
            assert!(app.session.is_file_reviewed(&path), "mode {mode:?}");
            assert!(app.is_hunk_reviewed(file_idx, 0), "mode {mode:?}");
            assert!(!app.should_collapse_file(file_idx), "mode {mode:?}");
            assert!(!app.should_collapse_hunk(file_idx, 0), "mode {mode:?}");
            assert!(matches!(
                app.line_annotations.get(app.diff_state.cursor_line),
                Some(AnnotatedLine::LineComment {
                    file_idx: candidate_file,
                    line: 31,
                    side: LineSide::New,
                    comment_idx: 0,
                }) if *candidate_file == file_idx
            ));
            assert!(
                app.diff_files.iter().enumerate().all(|(candidate, _)| app
                    .line_annotations
                    .iter()
                    .any(|annotation| matches!(
                        annotation,
                        AnnotatedLine::FileHeader { file_idx } if *file_idx == candidate
                    ))),
                "continuous view should contain every file header in {mode:?}"
            );
            assert!(
                app.line_annotations
                    .iter()
                    .all(|annotation| !matches!(annotation, AnnotatedLine::ReviewedBanner { .. })),
                "continuous view must not emit the focused-view reviewed banner in {mode:?}"
            );
            assert_eq!(
                app.total_lines(),
                app.line_annotations.len(),
                "logical-height parity after summary jump in {mode:?}"
            );

            // Render from the top in a viewport tall enough to include every
            // annotation. This catches drift between the collapse/reveal
            // predicates used by annotation building, height calculation, and
            // the two concrete renderers.
            app.diff_state.scroll_offset = 0;
            render_diff(&mut app, mode, width, 400);
            assert_parity(&app);
            let computed_rows: usize = (0..app.line_annotations.len())
                .map(|idx| annotation_row_height(&app, idx))
                .sum();
            assert_eq!(
                app.diff_row_to_annotation.len(),
                computed_rows,
                "full renderer/annotation row parity after summary jump in {mode:?}"
            );
        }
    }

    // ---- shared file preamble, gap/hunk-header and EOF-gap builders ----

    /// Text of every screen row the shared builders produce (file header,
    /// reviewed banner, hunk header, expander and hidden-lines stubs, file
    /// comment, binary label, spacing), keyed by annotation kind, drawn by the
    /// real renderer of `mode`.
    fn shared_builder_rows(app: &mut App, mode: DiffViewMode) -> Vec<(&'static str, String)> {
        app.diff_view_mode = mode;
        app.rebuild_annotations();
        let (w, h) = (120u16, 300u16);
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|frame| match mode {
                DiffViewMode::Unified => {
                    crate::ui::diff_unified::render_unified_diff(frame, app, Rect::new(0, 0, w, h));
                }
                DiffViewMode::SideBySide => {
                    crate::ui::diff_side_by_side::render_side_by_side_diff(
                        frame,
                        app,
                        Rect::new(0, 0, w, h),
                    );
                }
            })
            .expect("draw");
        let buf = terminal.backend().buffer().clone();
        let mut out = Vec::new();
        for row in 0..h {
            let text: String = (0..w).map(|x| buf[(x, row)].symbol().to_string()).collect();
            let inner = text.trim_matches('│').trim();
            let kind = if inner.starts_with("═══") {
                "FileHeader"
            } else if inner.starts_with("Marked reviewed") {
                "ReviewedBanner"
            } else if inner.starts_with("@@") || inner.starts_with("✓ @@") {
                "HunkHeader"
            } else if inner.starts_with("... ") && inner.contains("expand (") {
                "Expander"
            } else if inner.starts_with("... ") && inner.contains("lines hidden") {
                "HiddenLines"
            } else if inner.starts_with("(binary file)") {
                "BinaryOrEmpty"
            } else if inner.contains("overall the file looks good") {
                "FileComment"
            } else {
                continue;
            };
            out.push((kind, text.trim_end().to_string()));
        }
        out
    }

    fn assert_shared_rows_match(app: &mut App, required: &[&str]) {
        let unified = shared_builder_rows(app, DiffViewMode::Unified);
        let sbs = shared_builder_rows(app, DiffViewMode::SideBySide);
        for r in required {
            assert!(
                unified.iter().any(|(b, _)| b == r),
                "fixture lacks {r}: {unified:?}"
            );
        }
        assert_eq!(unified, sbs);
    }

    #[test]
    fn should_draw_identical_shared_rows_in_both_renderers() {
        let mut app = make_app();
        // A trailing gap with hidden lines and expanders for the first code file.
        let idx = app.diff_files.iter().position(|f| !f.is_binary).unwrap();
        app.file_line_count_cache.insert(idx, 10101);
        assert_shared_rows_match(
            &mut app,
            &[
                "FileHeader",
                "HunkHeader",
                "Expander",
                "HiddenLines",
                "FileComment",
                "BinaryOrEmpty",
            ],
        );
    }

    #[test]
    fn should_draw_identical_shared_rows_for_expanded_eof_in_both_renderers() {
        for bottom in [false, true] {
            let (mut app, _) = eof_gap_app(DiffViewMode::Unified, bottom);
            // Keep the fixture's top-of-file/EOF stubs but shrink the run so
            // the 300-row viewport shows the whole file.
            let eof = app
                .expanded_top
                .keys()
                .chain(app.expanded_bottom.keys())
                .next()
                .cloned()
                .unwrap();
            for map in [&mut app.expanded_top, &mut app.expanded_bottom] {
                if let Some(v) = map.get_mut(&eof) {
                    v.truncate(20);
                }
            }
            app.file_line_count_cache.insert(eof.file_idx, 10101);
            assert_shared_rows_match(&mut app, &["Expander", "HiddenLines"]);
        }
    }

    #[test]
    fn should_draw_identical_shared_rows_for_reviewed_file_in_both_renderers() {
        // Collapsed continuous view, then single-file view with the banner.
        let mut app = make_app();
        let path = app.diff_files[0].display_path().clone();
        app.session.get_file_mut(&path).unwrap().mark_reviewed();
        assert_shared_rows_match(&mut app, &["FileHeader"]);
        app.is_single_file_view = true;
        app.diff_state.current_file_idx = 0;
        app.session.get_file_mut(&path).unwrap().mark_reviewed();
        let unified = shared_builder_rows(&mut app, DiffViewMode::Unified);
        assert!(
            unified.iter().any(|(b, _)| *b == "ReviewedBanner"),
            "{unified:?}"
        );
        assert_eq!(
            unified,
            shared_builder_rows(&mut app, DiffViewMode::SideBySide)
        );
    }

    #[test]
    fn should_replace_existing_file_comment_with_inline_editor() {
        let mut app = section_app();
        let idx = app.diff_files.iter().position(|f| !f.is_binary).unwrap();
        app.input_mode = InputMode::Comment;
        app.comment_is_file_level = true;
        app.diff_state.current_file_idx = idx;
        let file = &app.diff_files[idx];
        let comment = &app
            .session
            .files
            .get(file.display_path())
            .unwrap()
            .file_comments[0];
        app.editing_comment_id = Some(comment.id.clone());
        app.comment_buffer = "edited file comment".to_string();
        let mut lines = Vec::new();
        let mut line_idx = 0;
        let mut input = crate::ui::diff_view::ReviewSectionState::default();
        crate::ui::diff_view::append_file_preamble(
            &app,
            &mut lines,
            &mut line_idx,
            0,
            idx,
            file,
            60,
            (0, 1000),
            &mut input,
        );
        assert!(
            input.annotation_offset.is_some(),
            "editing a file comment must replace its annotations"
        );
        assert!(
            input.cursor_logical_line.is_some(),
            "editing a file comment must place its cursor"
        );
        assert!(
            lines
                .iter()
                .map(row_text)
                .any(|s| s.contains("edited file comment"))
        );
        assert!(
            !lines
                .iter()
                .map(row_text)
                .any(|s| s.contains("overall the file looks good"))
        );
    }

    #[test]
    fn should_collapse_reviewed_file_hunks_in_both_renderers() {
        let mut app = section_app();
        let idx = app.diff_files.iter().position(|f| !f.is_binary).unwrap();
        let path = app.diff_files[idx].display_path().clone();
        app.session.get_file_mut(&path).unwrap().mark_reviewed();
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            let rows = shared_builder_rows(&mut app, mode);
            assert!(
                !rows.iter().any(|(kind, _)| *kind == "HunkHeader"),
                "reviewed file must collapse: {rows:?}"
            );
        }
    }

    #[test]
    fn should_stub_between_gap_of_exactly_one_batch_with_three_rows() {
        let mut app = section_app();
        app.expanded_top.clear();
        app.expanded_bottom.clear();
        let idx = app.diff_files.iter().position(|f| !f.is_binary).unwrap();
        let mut file = app.diff_files[idx].clone();
        file.hunks[1].new_start =
            file.hunks[0].new_start + file.hunks[0].new_count + crate::app::GAP_EXPAND_BATCH as u32;
        let mut lines = Vec::new();
        let mut line_idx = 0;
        crate::ui::diff_view::append_gap_and_hunk_header(
            &app,
            &mut lines,
            &mut line_idx,
            0,
            (0, 1000),
            &file,
            idx,
            1,
            |_, _, _| panic!("no expansions"),
        );
        assert_eq!(
            line_idx, 4,
            "Down, hidden-lines, Up, hunk-header at exactly one batch"
        );
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn should_expand_single_trailing_line_at_eof() {
        let mut app = section_app();
        app.expanded_top.clear();
        app.expanded_bottom.clear();
        let idx = app.diff_files.iter().position(|f| !f.is_binary).unwrap();
        let file = &app.diff_files[idx];
        let last = file.hunks.last().unwrap();
        app.file_line_count_cache
            .insert(idx, last.new_start + last.new_count);
        let mut lines = Vec::new();
        let mut line_idx = 0;
        crate::ui::diff_view::append_eof_gap(
            &app,
            &mut lines,
            &mut line_idx,
            0,
            (0, 1000),
            file,
            idx,
            |_, _, _| panic!("no expansions"),
        );
        assert_eq!(line_idx, 1, "one trailing source line must be expandable");
        assert_eq!(lines.len(), 1);
        assert!(row_text(&lines[0]).contains("expand"));
    }

    // ---- HABIT 4: remaining preamble / gap / hunk-header / EOF guards ----

    fn preamble_state(
        app: &App,
        file: &DiffFile,
        idx: usize,
        visible: (usize, usize),
    ) -> (
        Vec<String>,
        usize,
        crate::ui::diff_view::ReviewSectionState,
        crate::ui::diff_view::FileBody,
    ) {
        let mut lines = Vec::new();
        let mut line_idx = 0;
        let mut input = crate::ui::diff_view::ReviewSectionState::default();
        let body = crate::ui::diff_view::append_file_preamble(
            app,
            &mut lines,
            &mut line_idx,
            0,
            idx,
            file,
            60,
            visible,
            &mut input,
        );
        (lines.iter().map(row_text).collect(), line_idx, input, body)
    }

    fn code_idx(app: &App) -> usize {
        app.diff_files.iter().position(|f| !f.is_binary).unwrap()
    }

    fn start_file_comment_edit(app: &mut App, idx: usize, editing: bool) {
        app.input_mode = InputMode::Comment;
        app.comment_is_file_level = true;
        app.diff_state.current_file_idx = idx;
        app.comment_buffer = "edited file comment".to_string();
        app.comment_cursor = 6;
        if editing {
            let path = app.diff_files[idx].display_path().clone();
            let id = app.session.files[&path].file_comments[0].id.clone();
            app.editing_comment_id = Some(id);
        }
    }

    #[test]
    fn should_report_editor_geometry_for_edited_file_comment() {
        let mut app = section_app();
        let idx = code_idx(&app);
        start_file_comment_edit(&mut app, idx, true);
        let file = app.diff_files[idx].clone();
        let (rows, _, input, _) = preamble_state(&app, &file, idx, (0, 1000));
        let boxes = rows
            .iter()
            .filter(|r| r.contains("edited file comment"))
            .count();
        assert_eq!(
            boxes, 1,
            "only the replacing editor, no extra new-input box"
        );
        let (exp, info) = crate::ui::comment_panel::format_comment_input_lines(
            &app.theme,
            crate::ui::diff_view::comment_type_presentation(&app, &app.comment_type),
            &app.comment_buffer,
            app.comment_cursor,
            None,
            true,
            59,
            None,
            app.supports_keyboard_enhancement,
        );
        assert_eq!(input.cursor_column, 1 + info.column);
        assert!(input.cursor_column > 0);
        let (start, n, replaced) = input.annotation_offset.unwrap();
        assert_eq!(n, exp.len());
        assert!(
            replaced > 0,
            "replaced rows of the old comment are reported"
        );
        assert_eq!(input.input_box_range, Some((start, start + exp.len() - 1)));
    }

    #[test]
    fn should_report_geometry_for_new_file_comment_input() {
        let mut app = section_app();
        let idx = code_idx(&app);
        start_file_comment_edit(&mut app, idx, false);
        let file = app.diff_files[idx].clone();
        let (rows, _, input, _) = preamble_state(&app, &file, idx, (0, 1000));
        assert!(rows.iter().any(|r| r.contains("edited file comment")));
        assert!(
            rows.iter()
                .any(|r| r.contains("overall the file looks good"))
        );
        let (start, n, replaced) = input.annotation_offset.expect("new input annotation");
        assert_eq!(replaced, 0);
        assert!(n >= 3 && input.cursor_column >= 1);
        assert_eq!(input.input_box_range, Some((start, start + n - 1)));
    }

    #[test]
    fn should_show_vim_label_in_file_comment_input() {
        let mut app = section_app();
        let idx = code_idx(&app);
        start_file_comment_edit(&mut app, idx, false);
        app.comment_vim_enabled = true;
        let file = app.diff_files[idx].clone();
        let (rows, ..) = preamble_state(&app, &file, idx, (0, 1000));
        assert!(rows.iter().any(|r| r.contains("INSERT")), "{rows:?}");
        app.comment_vim_enabled = false;
        let (rows, ..) = preamble_state(&app, &file, idx, (0, 1000));
        assert!(!rows.iter().any(|r| r.contains("INSERT")));
    }

    #[test]
    fn should_hide_file_comments_of_unselected_commits() {
        let mut app = section_app();
        let idx = code_idx(&app);
        let path = app.diff_files[idx].display_path().clone();
        app.session.get_file_mut(&path).unwrap().file_comments[0].commit_id =
            Some("other".to_string());
        let file = app.diff_files[idx].clone();
        let (rows, ..) = preamble_state(&app, &file, idx, (0, 1000));
        assert!(
            rows.iter()
                .any(|r| r.contains("overall the file looks good"))
        );
        app.commit_selection_range = Some((0, 0));
        let (rows, ..) = preamble_state(&app, &file, idx, (0, 1000));
        assert!(
            !rows
                .iter()
                .any(|r| r.contains("overall the file looks good"))
        );
    }

    #[test]
    fn should_cull_offscreen_file_comment_but_keep_its_rows() {
        let app = section_app();
        let idx = code_idx(&app);
        let file = app.diff_files[idx].clone();
        let (full, full_idx, ..) = preamble_state(&app, &file, idx, (0, 1000));
        let (culled, culled_idx, ..) = preamble_state(&app, &file, idx, (500, 600));
        assert!(
            full.iter()
                .any(|r| r.contains("overall the file looks good"))
        );
        assert!(
            !culled
                .iter()
                .any(|r| r.contains("overall the file looks good"))
        );
        assert_eq!((culled.len(), culled_idx), (full.len(), full_idx));
    }

    #[test]
    fn should_name_foreign_author_of_file_comment() {
        let mut app = section_app();
        let idx = code_idx(&app);
        let path = app.diff_files[idx].display_path().clone();
        let file = app.diff_files[idx].clone();
        let (rows, ..) = preamble_state(&app, &file, idx, (0, 1000));
        assert!(!rows.iter().any(|r| r.contains("bob-the-author")));
        app.session.get_file_mut(&path).unwrap().file_comments[0].author =
            "bob-the-author".to_string();
        let (rows, ..) = preamble_state(&app, &file, idx, (0, 1000));
        assert!(rows.iter().any(|r| r.contains("bob-the-author")));
    }

    #[test]
    fn should_report_no_hunks_for_large_binary_or_empty_files() {
        use crate::ui::diff_view::FileBody;
        let app = section_app();
        let idx = code_idx(&app);
        let base = app.diff_files[idx].clone();
        let (_, _, _, body) = preamble_state(&app, &base, idx, (0, 1000));
        assert!(matches!(body, FileBody::Hunks));
        for tweak in [
            (|f: &mut DiffFile| f.is_too_large = true) as fn(&mut DiffFile),
            |f| f.is_binary = true,
            |f| f.hunks.clear(),
        ] {
            let mut f = base.clone();
            tweak(&mut f);
            let (rows, _, _, body) = preamble_state(&app, &f, idx, (0, 1000));
            assert!(matches!(body, FileBody::NoHunks));
            assert!(!rows.is_empty());
        }
    }

    fn gap_rows(app: &App, file: &DiffFile, idx: usize, hunk_idx: usize) -> (usize, bool) {
        let mut lines = Vec::new();
        let mut line_idx = 0;
        let collapsed = crate::ui::diff_view::append_gap_and_hunk_header(
            app,
            &mut lines,
            &mut line_idx,
            0,
            (0, 1000),
            file,
            idx,
            hunk_idx,
            |_, _, _| panic!("no expansions"),
        );
        (line_idx, collapsed)
    }

    #[test]
    fn should_stub_top_of_file_gap_of_exactly_one_batch_with_expander_only() {
        let mut app = section_app();
        app.expanded_top.clear();
        app.expanded_bottom.clear();
        let idx = code_idx(&app);
        let mut file = app.diff_files[idx].clone();
        file.hunks[0].new_start = crate::app::GAP_EXPAND_BATCH as u32 + 1;
        assert_eq!(gap_rows(&app, &file, idx, 0), (2, false));
        file.hunks[0].new_start += 1;
        assert_eq!(gap_rows(&app, &file, idx, 0), (3, false));
    }

    #[test]
    fn should_stub_eof_gap_of_exactly_one_batch_with_expander_only() {
        let mut app = section_app();
        app.expanded_top.clear();
        app.expanded_bottom.clear();
        let idx = code_idx(&app);
        let file = app.diff_files[idx].clone();
        let last = file.hunks.last().unwrap();
        let eof_start = last.new_start + last.new_count;
        let rows = |app: &App| {
            let mut lines = Vec::new();
            let mut line_idx = 0;
            crate::ui::diff_view::append_eof_gap(
                app,
                &mut lines,
                &mut line_idx,
                0,
                (0, 1000),
                &file,
                idx,
                |_, _, _| panic!("no expansions"),
            );
            line_idx
        };
        let mut app = app;
        app.file_line_count_cache
            .insert(idx, eof_start + crate::app::GAP_EXPAND_BATCH as u32 - 1);
        assert_eq!(rows(&app), 1);
        app.file_line_count_cache
            .insert(idx, eof_start + crate::app::GAP_EXPAND_BATCH as u32);
        assert_eq!(rows(&app), 2);
    }

    #[test]
    fn should_not_render_eof_gap_for_deleted_files() {
        let mut app = section_app();
        let idx = code_idx(&app);
        let mut file = app.diff_files[idx].clone();
        let last = file.hunks.last().unwrap();
        app.file_line_count_cache
            .insert(idx, last.new_start + last.new_count + 50);
        file.status = FileStatus::Deleted;
        let mut lines = Vec::new();
        let mut line_idx = 0;
        crate::ui::diff_view::append_eof_gap(
            &app,
            &mut lines,
            &mut line_idx,
            0,
            (0, 1000),
            &file,
            idx,
            |_, _, _| panic!("no expansions"),
        );
        assert_eq!((lines.len(), line_idx), (0, 0));
        file.status = FileStatus::Modified;
        crate::ui::diff_view::append_eof_gap(
            &app,
            &mut lines,
            &mut line_idx,
            0,
            (0, 1000),
            &file,
            idx,
            |_, _, _| panic!("no expansions"),
        );
        assert!(line_idx > 0);
    }

    #[test]
    fn should_collapse_reviewed_hunk_and_keep_next_hunks_expander() {
        let mut app = section_app();
        app.expanded_top.clear();
        app.expanded_bottom.clear();
        let idx = code_idx(&app);
        let mut file = app.diff_files[idx].clone();
        file.hunks[1].new_start = file.hunks[0].new_start
            + file.hunks[0].new_count
            + 2 * crate::app::GAP_EXPAND_BATCH as u32;
        app.diff_files[idx] = file.clone();
        let path = file.display_path().clone();
        // not reviewed: ↓, hidden lines, ↑, header; body kept
        assert_eq!(gap_rows(&app, &file, idx, 1), (4, false));
        // review hunk 0: hunk 0 collapses, its ↓ goes; hunk 1 keeps hidden
        // lines and its ↑
        let key = file.hunk_review_key(0).unwrap();
        app.session
            .get_file_mut(&path)
            .unwrap()
            .reviewed_hunks
            .insert(key);
        assert!(gap_rows(&app, &file, idx, 0).1, "reviewed hunk collapses");
        assert_eq!(gap_rows(&app, &file, idx, 1), (3, false));
        // review hunk 1 too: no open hunk touches the gap, header only
        let key = file.hunk_review_key(1).unwrap();
        app.session
            .get_file_mut(&path)
            .unwrap()
            .reviewed_hunks
            .insert(key);
        assert_eq!(gap_rows(&app, &file, idx, 1), (1, true));
    }

    #[test]
    fn should_keep_renderer_annotation_parity_beside_reviewed_hunks() {
        for (mode, width) in [
            (DiffViewMode::Unified, 120),
            (DiffViewMode::SideBySide, 160),
        ] {
            let mut app = make_app();
            // Review every other hunk so each gap shape shows up: ↑ only,
            // ↓ only, and none, plus an end-of-file gap.
            for file_idx in 0..app.diff_files.len() {
                let file = app.diff_files[file_idx].clone();
                if file.is_binary || file.hunks.is_empty() {
                    continue;
                }
                let last = file.hunks.last().unwrap();
                app.file_line_count_cache
                    .insert(file_idx, last.new_start + last.new_count + 50);
                for hunk_idx in (0..file.hunks.len()).step_by(2) {
                    let key = file.hunk_review_key(hunk_idx).unwrap();
                    app.session
                        .get_file_mut(file.display_path())
                        .unwrap()
                        .reviewed_hunks
                        .insert(key);
                }
            }
            app.diff_state.scroll_offset = 0;
            render_diff(&mut app, mode, width, 400);
            assert!(
                app.line_annotations
                    .iter()
                    .any(|a| matches!(a, AnnotatedLine::Expander { .. })),
                "fixture lacks a gap beside a reviewed hunk in {mode:?}"
            );
            assert_eq!(app.total_lines(), app.line_annotations.len(), "{mode:?}");
            assert_parity(&app);
            let computed_rows: usize = (0..app.line_annotations.len())
                .map(|idx| annotation_row_height(&app, idx))
                .sum();
            assert_eq!(app.diff_row_to_annotation.len(), computed_rows, "{mode:?}");
        }
    }

    #[test]
    fn should_drop_eof_gap_below_a_reviewed_last_hunk() {
        let mut app = section_app();
        app.expanded_top.clear();
        app.expanded_bottom.clear();
        let idx = code_idx(&app);
        let file = app.diff_files[idx].clone();
        let last_idx = file.hunks.len() - 1;
        let last = &file.hunks[last_idx];
        app.file_line_count_cache
            .insert(idx, last.new_start + last.new_count + 50);
        let eof_rows = |app: &App| {
            let mut lines = Vec::new();
            let mut line_idx = 0;
            crate::ui::diff_view::append_eof_gap(
                app,
                &mut lines,
                &mut line_idx,
                0,
                (0, 1000),
                &file,
                idx,
                |_, _, _| panic!("no expansions"),
            );
            line_idx
        };
        assert_eq!(eof_rows(&app), 2, "↓ and hidden lines");
        let key = file.hunk_review_key(last_idx).unwrap();
        app.session
            .get_file_mut(file.display_path())
            .unwrap()
            .reviewed_hunks
            .insert(key);
        assert_eq!(eof_rows(&app), 0);
    }
}
