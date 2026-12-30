use crate::app::*;
use crate::model::{DiffHunk, DiffLine, FileStatus, LineOrigin};
use crate::vcs::traits::VcsType;

struct MockVcs {
    info: VcsInfo,
    /// Total lines available in the "file" (1-indexed)
    total_lines: u32,
    reads: Option<std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>>,
}

impl VcsBackend for MockVcs {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn get_working_tree_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        Err(TuicrError::NoChanges)
    }

    fn fetch_context_lines(
        &self,
        _file_path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
        start_line: u32,
        end_line: u32,
    ) -> Result<Vec<DiffLine>> {
        let mut result = Vec::new();
        for line_num in start_line..=end_line.min(self.total_lines) {
            result.push(DiffLine {
                origin: LineOrigin::Context,
                content: format!("line {line_num}"),
                old_lineno: Some(line_num),
                new_lineno: Some(line_num),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            });
        }
        Ok(result)
    }

    fn file_line_count(
        &self,
        path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> Result<u32> {
        if let Some(reads) = &self.reads {
            reads.lock().unwrap().push(path.to_owned());
        }
        if path == Path::new("unavailable.rs") {
            return Err(TuicrError::NoChanges);
        }
        Ok(self.total_lines)
    }
}

pub(in crate::app) fn make_hunk(new_start: u32, new_count: u32) -> DiffHunk {
    let mut lines = Vec::new();
    for i in 0..new_count {
        lines.push(DiffLine {
            origin: LineOrigin::Context,
            content: format!("hunk line {}", new_start + i),
            old_lineno: Some(new_start + i),
            new_lineno: Some(new_start + i),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        });
    }
    DiffHunk {
        header: format!("@@ -{new_start},{new_count} +{new_start},{new_count} @@"),
        lines,
        old_start: new_start,
        old_count: new_count,
        new_start,
        new_count,
    }
}

pub(in crate::app) fn build_app_with_files(files: Vec<DiffFile>, total_lines: u32) -> App {
    let vcs_info = VcsInfo {
        root_path: PathBuf::from("/tmp"),
        head_commit: "abc123".to_string(),
        branch_name: Some("main".to_string()),
        vcs_type: VcsType::Git,
    };
    let session = ReviewSession::new(
        vcs_info.root_path.clone(),
        vcs_info.head_commit.clone(),
        vcs_info.branch_name.clone(),
        SessionDiffSource::WorkingTree,
    );

    App::build(
        Box::new(MockVcs {
            info: vcs_info.clone(),
            total_lines,
            reads: None,
        }),
        vcs_info,
        Theme::dark(),
        None,
        false,
        files,
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("failed to build test app")
}

pub(in crate::app) fn make_file_with_hunks(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
    let content_hash = DiffFile::compute_content_hash(&hunks);
    DiffFile {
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

fn hunk_diff_line(app: &App, file_idx: usize, hunk_idx: usize) -> usize {
    app.line_annotations
        .iter()
        .position(|line| {
            matches!(
                line,
                AnnotatedLine::DiffLine {
                    file_idx: candidate_file_idx,
                    hunk_idx: candidate_hunk_idx,
                    ..
                } if *candidate_file_idx == file_idx && *candidate_hunk_idx == hunk_idx
            )
        })
        .expect("missing hunk diff annotation")
}

fn assert_hunk_jumps_follow_rendered_headers(app: &mut App) {
    let headers: Vec<_> = app
        .line_annotations
        .iter()
        .enumerate()
        .filter_map(|(row, line)| matches!(line, AnnotatedLine::HunkHeader { .. }).then_some(row))
        .collect();
    assert!(headers.len() >= 2);
    assert_eq!(app.hunk_positions(), headers);
    for pair in headers.windows(2) {
        app.diff_state.cursor_line = pair[0];
        app.next_hunk();
        assert_eq!(app.diff_state.cursor_line, pair[1]);
        app.prev_hunk();
        assert_eq!(app.diff_state.cursor_line, pair[0]);
    }
}

#[test]
fn hunk_navigation_tracks_expanded_and_collapsed_context() {
    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        for single in [false, true] {
            let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(50, 5)]);
            let mut app = build_app_with_files(vec![file], 100);
            app.diff_view_mode = mode;
            app.is_single_file_view = single;
            app.rebuild_annotations();
            let gap = GapId {
                file_idx: 0,
                hunk_idx: 1,
            };
            for (direction, count) in [
                (ExpandDirection::Down, Some(20)),
                (ExpandDirection::Up, Some(10)),
                (ExpandDirection::Both, None),
            ] {
                app.expand_gap(gap.clone(), direction, count).unwrap();
                assert_hunk_jumps_follow_rendered_headers(&mut app);
            }
            app.collapse_gap(gap);
            assert_hunk_jumps_follow_rendered_headers(&mut app);
        }
    }
}

#[test]
fn hunk_navigation_counts_paired_changes_and_wrapped_comments() {
    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let mut first = make_hunk(1, 2);
        first.lines = vec![
            DiffLine {
                origin: LineOrigin::Deletion,
                content: "before".into(),
                old_lineno: Some(1),
                new_lineno: None,
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
            DiffLine {
                origin: LineOrigin::Addition,
                content: "after".into(),
                old_lineno: None,
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
            DiffLine {
                origin: LineOrigin::Context,
                content: "unchanged".into(),
                old_lineno: Some(2),
                new_lineno: Some(2),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
        ];
        let file = make_file_with_hunks("test.rs", vec![first, make_hunk(50, 5)]);
        let mut app = build_app_with_files(vec![file], 100);
        app.diff_view_mode = mode;
        app.diff_state.viewport_width = 40;
        let path = app.diff_files[0].display_path().clone();
        app.session.get_file_mut(&path).unwrap().add_line_comment(
            1,
            Comment::new(
                "A long comment that wraps over several rendered rows.\nAnother line.".into(),
                CommentType::from_id("note"),
                Some(LineSide::New),
            ),
        );
        app.session
            .get_file_mut(&path)
            .unwrap()
            .add_file_comment(Comment::new(
                "file comment\nsecond line".into(),
                CommentType::from_id("note"),
                None,
            ));
        app.rebuild_annotations();
        assert_hunk_jumps_follow_rendered_headers(&mut app);
    }
}

#[test]
fn hunk_navigation_renders_the_target_after_scrolling_expanded_context() {
    use ratatui::{Terminal, backend::TestBackend};
    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(50, 5)]);
        let mut app = build_app_with_files(vec![file], 100);
        app.diff_view_mode = mode;
        app.expand_gap(
            GapId {
                file_idx: 0,
                hunk_idx: 1,
            },
            ExpandDirection::Both,
            None,
        )
        .unwrap();
        let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>, app: &mut App| {
            terminal
                .draw(|frame| crate::ui::render(frame, app))
                .unwrap();
        };
        draw(&mut terminal, &mut app);
        app.diff_state.cursor_line = 1;
        app.next_hunk();
        draw(&mut terminal, &mut app);
        assert!(app.diff_state.scroll_offset > 0);
        assert!(
            app.diff_row_to_annotation
                .contains(&app.diff_state.cursor_line)
        );
        assert!(matches!(
            app.line_annotations[app.diff_state.cursor_line],
            AnnotatedLine::HunkHeader {
                file_idx: 0,
                hunk_idx: 1
            }
        ));
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("@@ -50,5 +50,5 @@"), "{mode:?}: {screen}");
        app.prev_hunk();
        draw(&mut terminal, &mut app);
        assert!(
            app.diff_row_to_annotation
                .contains(&app.diff_state.cursor_line)
        );
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("@@ -1,5 +1,5 @@"), "{mode:?}: {screen}");
    }
}

#[test]
fn hunk_navigation_crosses_asymmetric_files_with_hidden_middle_file() {
    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let files = vec![
            make_file_with_hunks("a.rs", vec![make_hunk(1, 5), make_hunk(50, 5)]),
            make_file_with_hunks("hidden.rs", vec![make_hunk(1, 5)]),
            make_file_with_hunks("z.rs", vec![make_hunk(30, 3)]),
        ];
        let mut app = build_app_with_files(files, 100);
        app.diff_view_mode = mode;
        let hidden = app.diff_files[1].display_path().clone();
        app.session.get_file_mut(&hidden).unwrap().mark_reviewed();
        app.set_show_reviewed(false);
        let last_path = app.diff_files[2].display_path().clone();
        app.session
            .get_file_mut(&last_path)
            .unwrap()
            .add_file_comment(Comment::new(
                "first line\nsecond line".into(),
                CommentType::from_id("note"),
                None,
            ));
        app.is_single_file_view = true;
        app.rebuild_annotations();
        app.diff_state.cursor_line = app
            .line_annotations
            .iter()
            .position(|line| {
                matches!(
                    line,
                    AnnotatedLine::HunkHeader {
                        file_idx: 0,
                        hunk_idx: 1
                    }
                )
            })
            .unwrap();
        app.next_hunk();
        assert_eq!(app.diff_state.current_file_idx, 2);
        assert!(matches!(
            app.line_annotations[app.diff_state.cursor_line],
            AnnotatedLine::HunkHeader {
                file_idx: 2,
                hunk_idx: 0
            }
        ));
        app.prev_hunk();
        assert_eq!(app.diff_state.current_file_idx, 0);
        assert!(matches!(
            app.line_annotations[app.diff_state.cursor_line],
            AnnotatedLine::HunkHeader {
                file_idx: 0,
                hunk_idx: 1
            }
        ));
    }
}

#[test]
fn should_cycle_forward_through_review_file_and_line_comments() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);
    app.diff_state.viewport_height = 4;
    app.session.review_comments.push(Comment::new(
        "review".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    let path = app.diff_files[0].display_path().clone();
    let review = app.session.get_file_mut(&path).unwrap();
    review.add_file_comment(Comment::new(
        "file".to_string(),
        CommentType::from_id("suggestion"),
        None,
    ));
    review.add_line_comment(
        2,
        Comment::new(
            "line".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );
    app.rebuild_annotations();

    app.diff_state.cursor_line = 0;

    app.next_comment();
    let first_comment = app.diff_state.cursor_line;
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::ReviewComment { comment_idx: 0 })
    ));

    app.next_comment();
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::FileComment {
            file_idx: 0,
            comment_idx: 0
        })
    ));

    app.next_comment();
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::LineComment {
            file_idx: 0,
            line: 2,
            side: LineSide::New,
            comment_idx: 0
        })
    ));

    app.next_comment();
    assert_eq!(app.diff_state.cursor_line, first_comment);
}

#[test]
fn should_cycle_backward_and_skip_current_multiline_comment() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);
    app.session.review_comments.push(Comment::new(
        "review".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    let path = app.diff_files[0].display_path().clone();
    let review = app.session.get_file_mut(&path).unwrap();
    review.add_file_comment(Comment::new(
        "file\nbody".to_string(),
        CommentType::from_id("suggestion"),
        None,
    ));
    review.add_line_comment(
        2,
        Comment::new(
            "line".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );
    app.rebuild_annotations();

    let file_comment = app
        .line_annotations
        .iter()
        .position(|line| {
            matches!(
                line,
                AnnotatedLine::FileComment {
                    file_idx: 0,
                    comment_idx: 0
                }
            )
        })
        .expect("missing annotation");
    app.diff_state.cursor_line = file_comment + 2;

    app.prev_comment();

    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::ReviewComment { comment_idx: 0 })
    ));
}

#[test]
fn should_wrap_backward_to_last_comment() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);
    let path = app.diff_files[0].display_path().clone();
    let review = app.session.get_file_mut(&path).unwrap();
    review.add_file_comment(Comment::new(
        "file".to_string(),
        CommentType::from_id("suggestion"),
        None,
    ));
    review.add_line_comment(
        2,
        Comment::new(
            "line".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ),
    );
    app.rebuild_annotations();
    app.diff_state.cursor_line = 0;

    app.prev_comment();

    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::LineComment {
            file_idx: 0,
            line: 2,
            side: LineSide::New,
            comment_idx: 0
        })
    ));
}

#[test]
fn should_report_when_no_comments_exist() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);

    app.next_comment();

    assert_eq!(app.message.as_ref().unwrap().content, "No comments");
}

#[test]
fn should_toggle_hunk_reviewed_from_header() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);
    let path = app.diff_files[0].display_path().clone();
    let key = app.diff_files[0].hunk_review_key(0).unwrap();

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");
    app.toggle_hunk_reviewed();

    assert!(app.session.is_hunk_reviewed(&path, &key));
    assert_eq!(
        app.message.as_ref().unwrap().content,
        "Hunk marked reviewed"
    );
    assert!(matches!(
        app.line_annotations[app.diff_state.cursor_line],
        AnnotatedLine::HunkHeader {
            file_idx: 0,
            hunk_idx: 0
        }
    ));
}

#[test]
fn should_toggle_hunk_reviewed_from_diff_line() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);
    let path = app.diff_files[0].display_path().clone();
    let key = app.diff_files[0].hunk_review_key(0).unwrap();

    app.diff_state.cursor_line = hunk_diff_line(&app, 0, 0);
    app.toggle_hunk_reviewed();

    assert!(app.session.is_hunk_reviewed(&path, &key));
}

#[test]
fn should_warn_when_toggling_hunk_outside_hunk() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);
    let path = app.diff_files[0].display_path().clone();
    let key = app.diff_files[0].hunk_review_key(0).unwrap();

    app.diff_state.cursor_line = 0;
    app.toggle_hunk_reviewed();

    assert!(!app.session.is_hunk_reviewed(&path, &key));
    assert_eq!(
        app.message.as_ref().unwrap().content,
        "Move cursor to a hunk to toggle reviewed"
    );
    assert_eq!(
        app.message.as_ref().unwrap().message_type,
        MessageType::Warning
    );
}

#[test]
fn should_fold_reviewed_hunk_body() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3), make_hunk(10, 2)]);
    let mut app = build_app_with_files(vec![file], 20);
    let before = app.total_lines();

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");
    app.toggle_hunk_reviewed();

    // The three body lines fold; the small gap keeps hunk 1's expander, now `↑`
    // instead of `↕`, so the row count there does not change.
    assert_eq!(app.total_lines(), before - 3);
    assert!(!app.line_annotations.iter().any(|line| {
        matches!(
            line,
            AnnotatedLine::DiffLine {
                file_idx: 0,
                hunk_idx: 0,
                ..
            }
        )
    }));
    assert_eq!(
        gap_annotations(&app, 1),
        vec![expander_row(1, ExpandDirection::Up)]
    );
    assert!(app.line_annotations.iter().any(|line| {
        matches!(
            line,
            AnnotatedLine::DiffLine {
                file_idx: 0,
                hunk_idx: 1,
                ..
            }
        )
    }));
}

#[test]
fn should_keep_file_and_hunk_reviewed_state_independent() {
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 3)]);
    let mut app = build_app_with_files(vec![file], 20);
    let path = app.diff_files[0].display_path().clone();
    let key = app.diff_files[0].hunk_review_key(0).unwrap();

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");
    app.toggle_hunk_reviewed();
    app.toggle_reviewed_for_file_idx(0, false);

    assert!(app.session.is_file_reviewed(&path));
    assert!(app.session.is_hunk_reviewed(&path, &key));
}

#[test]
fn should_expand_up_from_first_hunk() {
    // given: file with 50-line gap before first hunk (hunk starts at line 51)
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };

    // when: expand Up with limit 20 (reveals lines closest to hunk)
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(20))
        .unwrap();

    // then: 20 lines expanded from the bottom of the gap (lines 31-50)
    let content = app.expanded_bottom.get(&gap_id).unwrap();
    assert_eq!(content.len(), 20);
    assert_eq!(content[0].new_lineno, Some(31));
    assert_eq!(content[19].new_lineno, Some(50));
}

#[test]
fn should_not_expand_gap_for_zero_limit() {
    // given: file with 50-line gap before first hunk
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };

    // when: expanding zero lines in each direction
    for dir in [ExpandDirection::Down, ExpandDirection::Up] {
        app.expand_gap(gap_id.clone(), dir, Some(0)).unwrap();
    }

    // then: nothing is revealed (a zero limit must not fetch one line)
    assert!(app.expanded_top.get(&gap_id).is_none_or(|v| v.is_empty()));
    assert!(
        app.expanded_bottom
            .get(&gap_id)
            .is_none_or(|v| v.is_empty())
    );
}

#[cfg(target_pointer_width = "64")]
#[test]
fn should_expand_whole_gap_for_oversized_up_limit() {
    // given: 50-line gap; limit wraps to 1 if truncated with `as u32`
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };

    // when
    app.expand_gap(
        gap_id.clone(),
        ExpandDirection::Up,
        Some(u32::MAX as usize + 2),
    )
    .unwrap();

    // then: the entire gap is revealed
    assert_eq!(app.expanded_bottom.get(&gap_id).unwrap().len(), 50);
}

#[test]
fn should_expand_all_lines_with_both_direction() {
    // given: file with 50-line gap before first hunk
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };

    // when: expand Both (all remaining)
    app.expand_gap(gap_id.clone(), ExpandDirection::Both, None)
        .unwrap();

    // then: all 50 lines in expanded_top
    let content = app.expanded_top.get(&gap_id).unwrap();
    assert_eq!(content.len(), 50);
    assert_eq!(content[0].new_lineno, Some(1));
    assert_eq!(content[49].new_lineno, Some(50));
}

#[test]
fn should_expand_down_from_upper_hunk() {
    // given: file with two hunks, gap of 24 lines (6..29) between them
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(30, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // when: expand Down with limit 10
    app.expand_gap(gap_id.clone(), ExpandDirection::Down, Some(10))
        .unwrap();

    // then: 10 lines from top of gap (lines 6-15)
    let content = app.expanded_top.get(&gap_id).unwrap();
    assert_eq!(content.len(), 10);
    assert_eq!(content[0].new_lineno, Some(6));
    assert_eq!(content[9].new_lineno, Some(15));
}

#[test]
fn should_expand_up_from_lower_hunk() {
    // given: file with two hunks, gap of 24 lines (6..29) between them
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(30, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // when: expand Up with limit 10
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(10))
        .unwrap();

    // then: 10 lines from bottom of gap (lines 20-29)
    let content = app.expanded_bottom.get(&gap_id).unwrap();
    assert_eq!(content.len(), 10);
    assert_eq!(content[0].new_lineno, Some(20));
    assert_eq!(content[9].new_lineno, Some(29));
}

#[test]
fn should_append_on_subsequent_down_expand() {
    // given: already expanded 20 lines down
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(50, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Down, Some(20))
        .unwrap();

    // when: expand Down 20 more
    app.expand_gap(gap_id.clone(), ExpandDirection::Down, Some(20))
        .unwrap();

    // then: 40 lines total in top
    let content = app.expanded_top.get(&gap_id).unwrap();
    assert_eq!(content.len(), 40);
    assert_eq!(content[0].new_lineno, Some(6));
    assert_eq!(content[39].new_lineno, Some(45));
}

#[test]
fn should_prepend_on_subsequent_up_expand() {
    // given: already expanded 10 lines up from bottom
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(50, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(10))
        .unwrap();

    // when: expand Up 10 more
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(10))
        .unwrap();

    // then: 20 lines total in bottom, in ascending order
    let content = app.expanded_bottom.get(&gap_id).unwrap();
    assert_eq!(content.len(), 20);
    assert_eq!(content[0].new_lineno, Some(30));
    assert_eq!(content[19].new_lineno, Some(49));
}

#[test]
fn should_cap_at_gap_boundaries() {
    // given: file with 50-line gap, already expanded 40 up
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(40))
        .unwrap();

    // when: expand Up 20 more (only 10 remain)
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(20))
        .unwrap();

    // then: all 50 lines in bottom
    let content = app.expanded_bottom.get(&gap_id).unwrap();
    assert_eq!(content.len(), 50);
    assert_eq!(content[0].new_lineno, Some(1));
}

#[test]
fn should_show_up_expander_for_top_of_file_partial() {
    // given: file with 50-line gap, expanded 20 lines up
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(20))
        .unwrap();

    // then: should have ↑ expander + hidden lines annotation
    let expander_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, direction: ExpandDirection::Up } if *g == gap_id))
            .count();
    assert_eq!(expander_count, 1);

    let hidden_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::HiddenLines { gap_id: g, .. } if *g == gap_id))
        .count();
    assert_eq!(hidden_count, 1, "should show hidden lines count");

    let expanded_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::ExpandedContext { gap_id: g, .. } if *g == gap_id))
        .count();
    assert_eq!(expanded_count, 20);
}

#[test]
fn should_not_show_expander_when_fully_expanded() {
    // given: file with 50-line gap, fully expanded
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Both, None)
        .unwrap();

    // then: no expander or hidden lines
    let expander_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, .. } if *g == gap_id))
        .count();
    assert_eq!(expander_count, 0);
}

#[test]
fn should_show_merged_expander_for_small_between_hunk_gap() {
    // given: file with two hunks and a 15-line gap between them
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(21, 5)]);
    let app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // then: should show single ↕ expander (gap=15, < 20)
    let both_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, direction: ExpandDirection::Both } if *g == gap_id))
            .count();
    assert_eq!(both_count, 1, "small gap should show merged ↕ expander");
}

#[test]
fn should_show_split_expanders_for_large_between_hunk_gap() {
    // given: file with two hunks and a 30-line gap between them
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(36, 5)]);
    let app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // then: should show ↓ + hidden + ↑
    let down_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, direction: ExpandDirection::Down } if *g == gap_id))
            .count();
    let up_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, direction: ExpandDirection::Up } if *g == gap_id))
            .count();
    let hidden_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::HiddenLines { gap_id: g, .. } if *g == gap_id))
        .count();
    assert_eq!(down_count, 1);
    assert_eq!(up_count, 1);
    assert_eq!(hidden_count, 1);
}

#[test]
fn should_expand_gap_in_correct_file_not_adjacent_file() {
    // given: two files, each with a gap before the first hunk
    let file0 = make_file_with_hunks("a.rs", vec![make_hunk(31, 5)]);
    let file1 = make_file_with_hunks("b.rs", vec![make_hunk(21, 5)]);
    let mut app = build_app_with_files(vec![file0, file1], 100);

    let gap_id_file1 = GapId {
        file_idx: 1,
        hunk_idx: 0,
    };

    // when: expand gap in file1
    app.expand_gap(gap_id_file1.clone(), ExpandDirection::Up, Some(10))
        .unwrap();

    // then: expanded content is for file1's gap (10 lines from bottom)
    let content = app.expanded_bottom.get(&gap_id_file1).unwrap();
    assert_eq!(content.len(), 10);
    assert_eq!(content[9].new_lineno, Some(20));

    // and file0's gap should not be expanded
    let gap_id_file0 = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    assert!(
        !app.expanded_top.contains_key(&gap_id_file0)
            && !app.expanded_bottom.contains_key(&gap_id_file0)
    );
}

#[test]
fn should_noop_when_already_fully_expanded() {
    // given: file with 10-line gap, fully expanded
    let file = make_file_with_hunks("test.rs", vec![make_hunk(11, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Both, None)
        .unwrap();
    let len_before = app.expanded_top.get(&gap_id).unwrap().len();

    // when: try to expand again
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(20))
        .unwrap();

    // then: no change
    let len_after = app.expanded_top.get(&gap_id).unwrap().len();
    assert_eq!(len_before, len_after);
}

#[test]
fn should_expand_small_gap_fully_even_with_large_limit() {
    // given: file with 5-line gap
    let file = make_file_with_hunks("test.rs", vec![make_hunk(6, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };

    // when: expand Up with limit 20 (gap is only 5 lines)
    app.expand_gap(gap_id.clone(), ExpandDirection::Up, Some(20))
        .unwrap();

    // then: all 5 lines expanded, no expander remaining
    let content = app.expanded_bottom.get(&gap_id).unwrap();
    assert_eq!(content.len(), 5);

    let expander_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, .. } if *g == gap_id))
        .count();
    assert_eq!(expander_count, 0);
}

#[test]
fn should_merge_to_both_when_remaining_drops_below_batch() {
    // given: 30-line between-hunk gap, expand 20 down => 10 remaining
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(36, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Down, Some(20))
        .unwrap();

    // then: remaining=10, should show ↕ merged expander
    let both_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, direction: ExpandDirection::Both } if *g == gap_id))
            .count();
    assert_eq!(both_count, 1, "should merge to ↕ when <20 remaining");
}

fn cursor_new_lineno(app: &App) -> Option<u32> {
    match &app.line_annotations[app.diff_state.cursor_line] {
        AnnotatedLine::DiffLine { new_lineno, .. }
        | AnnotatedLine::SideBySideLine { new_lineno, .. } => *new_lineno,
        AnnotatedLine::ExpandedContext { gap_id, line_idx } => app
            .get_expanded_line(gap_id, *line_idx)
            .and_then(|l| l.new_lineno),
        _ => None,
    }
}

fn cursor_old_lineno(app: &App) -> Option<u32> {
    match &app.line_annotations[app.diff_state.cursor_line] {
        AnnotatedLine::DiffLine { old_lineno, .. }
        | AnnotatedLine::SideBySideLine { old_lineno, .. } => *old_lineno,
        AnnotatedLine::ExpandedContext { gap_id, line_idx } => app
            .get_expanded_line(gap_id, *line_idx)
            .and_then(|l| l.old_lineno),
        _ => None,
    }
}

#[test]
fn should_expand_collapsed_gap_when_jumping_into_it() {
    // given: file with a 50-line gap before the first hunk (hunk @ line 51)
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    assert!(!app.expanded_top.contains_key(&gap_id));
    assert!(!app.expanded_bottom.contains_key(&gap_id));

    // when: jump to line 30, which lives inside the collapsed gap
    app.go_to_source_line(30, LineSide::New);

    // then: the gap was expanded and the cursor sits on the line whose
    // new_lineno is exactly 30
    assert_eq!(cursor_new_lineno(&app), Some(30));
}

#[test]
fn should_not_expand_when_line_is_already_in_a_hunk() {
    // Line 52 lives inside the hunk's own range, not in a gap — no
    // expansion should occur.
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };

    app.go_to_source_line(52, LineSide::New);

    assert!(!app.expanded_top.contains_key(&gap_id));
    assert!(!app.expanded_bottom.contains_key(&gap_id));
}

#[test]
fn should_expand_old_side_gap_when_jumping_with_o_prefix() {
    // Symmetric gap (offset = 0): `make_hunk` keeps old_start == new_start
    // and the mock VCS returns context lines with old_lineno == new_lineno.
    // We verify the side=Old path of go_to_source_line works end-to-end:
    // the gap auto-expands and the cursor lands on old line 30.
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);

    app.go_to_source_line(30, LineSide::Old);

    assert_eq!(cursor_old_lineno(&app), Some(30));
}

#[test]
fn should_expand_up_when_cursor_is_below_the_gap() {
    // Two hunks: hunk0 at lines 1-5, hunk1 at lines 50-54. Gap between
    // them spans new lines 6..=49. Move the cursor onto hunk1, then
    // jump to line 30 — expansion should come from the bottom of the
    // gap (Up) since the cursor sits below it.
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5), make_hunk(50, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    let hunk1_header_idx = app
        .line_annotations
        .iter()
        .enumerate()
        .find_map(|(i, a)| match a {
            AnnotatedLine::HunkHeader { hunk_idx: 1, .. } => Some(i),
            _ => None,
        })
        .expect("hunk 1 header should exist");
    app.diff_state.cursor_line = hunk1_header_idx + 1;

    app.go_to_source_line(30, LineSide::New);

    assert_eq!(cursor_new_lineno(&app), Some(30));
    assert!(
        !app.expanded_top.contains_key(&gap_id),
        "no top expansion when cursor is below the gap"
    );
    // Gap covers new lines 6..=49 (44 lines). Up expansion to reach
    // line 30 reveals lines 30..=49 = 20 lines.
    let bot_len = app.expanded_bottom.get(&gap_id).map_or(0, |v| v.len());
    assert_eq!(bot_len, 20);
    let has_down_expander = app.line_annotations.iter().any(|a| {
        matches!(
            a,
            AnnotatedLine::Expander {
                gap_id: g,
                direction: ExpandDirection::Down,
            } if *g == gap_id
        )
    });
    assert!(
        has_down_expander,
        "remaining hidden lines need a `↓` expander above the cursor"
    );
}

#[test]
fn should_expand_only_up_to_target_line_not_full_gap() {
    // Gap before hunk spans new lines 1..=50. Jumping to line 20 should
    // reveal lines 1..=20 and leave 21..=50 collapsed behind an
    // `↑` expander.
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };

    app.go_to_source_line(20, LineSide::New);

    assert_eq!(cursor_new_lineno(&app), Some(20));
    let top_len = app.expanded_top.get(&gap_id).map_or(0, |v| v.len());
    assert_eq!(top_len, 20, "only the lines up to the target should expand");
    assert!(
        !app.expanded_bottom.contains_key(&gap_id),
        "no bottom expansion should happen for a downward jump"
    );
    // The unexpanded remainder (30 lines) should still be reachable through
    // an `↑` expander between the cursor and the next hunk.
    let has_up_expander = app.line_annotations.iter().any(|a| {
        matches!(
            a,
            AnnotatedLine::Expander {
                gap_id: g,
                direction: ExpandDirection::Up,
            } if *g == gap_id
        )
    });
    assert!(
        has_up_expander,
        "remaining hidden lines need an `↑` expander"
    );
}

#[test]
fn should_show_end_of_file_expander() {
    // given: file with hunk at lines 1-5 and total 100 lines (95 lines after hunk)
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5)]);
    let app = build_app_with_files(vec![file], 100);
    let eof_gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1, // hunks.len() == 1
    };

    // then: should have ↓ expander for end-of-file gap
    let expander_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, direction: ExpandDirection::Down } if *g == eof_gap_id))
            .count();
    assert_eq!(expander_count, 1, "should show ↓ expander at end of file");

    // and: should have HiddenLines (95 lines > 20)
    let hidden_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::HiddenLines { gap_id: g, count } if *g == eof_gap_id && *count == 95))
            .count();
    assert_eq!(hidden_count, 1, "should show hidden lines count");

    // and: total_lines() must match line_annotations.len()
    assert_eq!(
        app.total_lines(),
        app.line_annotations.len(),
        "file_render_height sum must match annotation count"
    );
}

#[test]
fn should_expand_down_at_end_of_file() {
    // given: file with hunk at lines 1-5, total 100 lines
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let eof_gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // when: expand Down 20 lines
    app.expand_gap(eof_gap_id.clone(), ExpandDirection::Down, Some(20))
        .unwrap();

    // then: 20 lines expanded from start of EOF gap (lines 6-25)
    let content = app.expanded_top.get(&eof_gap_id).unwrap();
    assert_eq!(content.len(), 20);
    assert_eq!(content[0].new_lineno, Some(6));
    assert_eq!(content[19].new_lineno, Some(25));
}

#[test]
fn should_not_show_eof_gap_when_hunk_ends_at_file_end() {
    // given: file with hunk at lines 1-100 and total 100 lines (no gap)
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 100)]);
    let app = build_app_with_files(vec![file], 100);
    let eof_gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // then: no expander for end-of-file
    let expander_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, .. } if *g == eof_gap_id))
        .count();
    assert_eq!(
        expander_count, 0,
        "no EOF expander when hunk covers entire file"
    );
}

#[test]
fn should_handle_subsequent_eof_expansions() {
    // given: file with hunk at lines 1-5, total 50 lines, already expanded 20
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 5)]);
    let mut app = build_app_with_files(vec![file], 50);
    let eof_gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(eof_gap_id.clone(), ExpandDirection::Down, Some(20))
        .unwrap();

    // when: expand Down 20 more
    app.expand_gap(eof_gap_id.clone(), ExpandDirection::Down, Some(20))
        .unwrap();

    // then: 40 lines total (lines 6-45)
    let content = app.expanded_top.get(&eof_gap_id).unwrap();
    assert_eq!(content.len(), 40);
    assert_eq!(content[0].new_lineno, Some(6));
    assert_eq!(content[39].new_lineno, Some(45));
}

#[test]
fn should_show_small_eof_gap_expander_without_hidden_lines() {
    // given: file with hunk at lines 1-90 and total 100 lines (10-line gap)
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 90)]);
    let app = build_app_with_files(vec![file], 100);
    let eof_gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // then: should have ↓ expander
    let expander_count = app
            .line_annotations
            .iter()
            .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, direction: ExpandDirection::Down } if *g == eof_gap_id))
            .count();
    assert_eq!(expander_count, 1);

    // and: should NOT have HiddenLines (10 <= 20)
    let hidden_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::HiddenLines { gap_id: g, .. } if *g == eof_gap_id))
        .count();
    assert_eq!(
        hidden_count, 0,
        "small EOF gap should not show hidden lines"
    );
}

#[test]
fn total_lines_must_match_annotations_with_remote_threads() {
    // Regression: file_render_height previously ignored RemoteThreadLine
    // rows pushed by rebuild_annotations, so max_scroll_offset clamped
    // above the tail of a remote thread on the last line of the last file.
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let files = vec![
        make_file_with_hunks("a.rs", vec![make_hunk(1, 5)]),
        make_file_with_hunks("b.rs", vec![make_hunk(1, 1)]),
    ];
    let mut app = build_app_with_files(files, 1);
    app.sync_viewport_width(80);

    app.forge_review_threads = vec![RemoteReviewThread {
        id: "T1".into(),
        path: "b.rs".into(),
        line: Some(1),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![RemoteReviewComment {
            id: "C1".into(),
            author: Some("alice".into()),
            body: "first\nsecond\nthird\nfourth".into(),
            url: "https://example.com/c1".into(),
            ..Default::default()
        }],
    }];
    app.rebuild_annotations();

    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn total_lines_must_match_annotations_when_commit_scoped_comment_is_hidden() {
    // Regression: file_render_body_height counted all comments unconditionally
    // while rebuild_annotations and the renderers filtered commit-hidden ones,
    // so total_lines() exceeded line_annotations.len() and scroll math drifted.
    let files = vec![make_file_with_hunks("a.rs", vec![make_hunk(1, 5)])];
    let mut app = build_app_with_files(files, 5);
    app.sync_viewport_width(80);

    // Add a line comment scoped to commit "aaa" on line 1.
    let mut comment = Comment::new(
        "scoped to aaa".to_string(),
        CommentType::from_id("note"),
        Some(LineSide::New),
    );
    comment.commit_id = Some("aaa".to_string());
    app.session
        .files
        .get_mut(&PathBuf::from("a.rs"))
        .unwrap()
        .add_line_comment(1, comment);

    // Select a different commit "bbb" so the comment is hidden.
    app.review_commits = vec![
        crate::vcs::traits::CommitInfo {
            id: "aaa".to_string(),
            short_id: "aaa".to_string(),
            branch_name: None,
            summary: "commit aaa".to_string(),
            body: None,
            author: "tester".to_string(),
            time: chrono::Utc::now(),
        },
        crate::vcs::traits::CommitInfo {
            id: "bbb".to_string(),
            short_id: "bbb".to_string(),
            branch_name: None,
            summary: "commit bbb".to_string(),
            body: None,
            author: "tester".to_string(),
            time: chrono::Utc::now(),
        },
    ];
    app.commit_selection_range = Some((1, 1)); // only "bbb"

    app.rebuild_annotations();

    assert_eq!(
        app.total_lines(),
        app.line_annotations.len(),
        "total_lines must match annotations when a commit-scoped comment is filtered out"
    );
}

#[test]
fn comment_navigator_items_follow_rendered_comment_order() {
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let files = vec![
        make_file_with_hunks("a.rs", vec![make_hunk(1, 1)]),
        make_file_with_hunks("b.rs", vec![make_hunk(1, 2)]),
    ];
    let mut app = build_app_with_files(files, 10);
    app.sync_viewport_width(80);

    app.session.review_comments.push(Comment::new(
        "review-level".to_string(),
        CommentType::from_id("note"),
        None,
    ));
    app.session
        .files
        .get_mut(&PathBuf::from("a.rs"))
        .unwrap()
        .file_comments
        .push(Comment::new(
            "file-level".to_string(),
            CommentType::from_id("suggestion"),
            None,
        ));
    app.session
        .files
        .get_mut(&PathBuf::from("b.rs"))
        .unwrap()
        .line_comments
        .entry(2)
        .or_default()
        .push(Comment::new(
            "line-level".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ));
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "T1".into(),
        path: "b.rs".into(),
        line: Some(2),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![RemoteReviewComment {
            id: "C1".into(),
            author: Some("alice".into()),
            body: "remote-thread".into(),
            url: "https://example.com/c1".into(),
            ..Default::default()
        }],
    }];
    app.rebuild_annotations();

    let items = app.build_comment_navigator_items();

    assert_eq!(items.len(), 4);
    assert!(matches!(
        items[0].key,
        CommentNavigatorKey::Review { comment_idx: 0 }
    ));
    assert!(matches!(
        items[1].key,
        CommentNavigatorKey::File {
            file_idx: 0,
            comment_idx: 0
        }
    ));
    assert!(matches!(
        items[2].key,
        CommentNavigatorKey::Line {
            file_idx: 1,
            line: 2,
            side: LineSide::New,
            comment_idx: 0
        }
    ));
    assert!(matches!(
        items[3].key,
        CommentNavigatorKey::Remote { thread_idx: 0 }
    ));
    assert_eq!(items[3].author.as_deref(), Some("alice"));
}

#[test]
fn comment_navigator_includes_remote_review_summary() {
    use crate::forge::remote_comments::{RemoteReviewState, RemoteReviewSummary};

    let file = make_file_with_hunks("a.rs", vec![make_hunk(1, 1)]);
    let mut app = build_app_with_files(vec![file], 10);
    app.sync_viewport_width(80);

    app.forge_review_summaries = vec![RemoteReviewSummary {
        id: "PRR_1".into(),
        author: Some("alice".into()),
        body: "Overall LGTM".into(),
        state: RemoteReviewState::Commented,
        created_at: None,
        url: "https://example.com/r/1".into(),
    }];
    app.rebuild_annotations();

    let items = app.build_comment_navigator_items();

    // Summary appears as the first navigator item — review-scope, before files.
    assert!(matches!(
        items[0].key,
        CommentNavigatorKey::RemoteReview { summary_idx: 0 }
    ));
    assert_eq!(items[0].author.as_deref(), Some("alice"));
    assert!(items[0].path.is_none());
    assert!(items[0].line.is_none());

    // Scroll math stays consistent: annotation count matches total_lines.
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn jump_to_selected_comment_uses_comment_annotation_target() {
    let file = make_file_with_hunks("a.rs", vec![make_hunk(1, 2)]);
    let mut app = build_app_with_files(vec![file], 10);
    app.sync_viewport_width(80);
    app.diff_state.viewport_height = 5;
    app.session
        .files
        .get_mut(&PathBuf::from("a.rs"))
        .unwrap()
        .line_comments
        .entry(2)
        .or_default()
        .push(Comment::new(
            "line-level".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        ));
    app.rebuild_annotations();
    let items = app.build_comment_navigator_items();
    let target = items[0].target_annotation;
    let expected_scroll = target
        .saturating_sub(app.diff_state.viewport_height / 2)
        .min(app.max_scroll_offset());

    app.focused_panel = FocusedPanel::Comments;
    app.comment_navigator_state.select(0);

    assert!(app.jump_to_selected_comment());
    assert_eq!(app.diff_state.cursor_line, target);
    assert_eq!(app.diff_state.scroll_offset, expected_scroll);
    assert_eq!(app.focused_panel, FocusedPanel::Diff);
}

#[test]
fn should_update_current_file_when_navigating_to_remote_comment() {
    use crate::forge::remote_comments::{
        RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let files = vec![
        make_file_with_hunks("a.rs", vec![make_hunk(1, 1)]),
        make_file_with_hunks("b.rs", vec![make_hunk(1, 2)]),
    ];
    let mut app = build_app_with_files(files, 10);
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "T1".into(),
        path: "b.rs".into(),
        line: Some(2),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![RemoteReviewComment {
            id: "C1".into(),
            author: Some("alice".into()),
            body: "remote-thread".into(),
            url: "https://example.com/c1".into(),
            ..Default::default()
        }],
    }];
    app.rebuild_annotations();
    app.diff_state.current_file_idx = 0;
    app.diff_state.cursor_line = 0;

    app.next_comment();

    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::RemoteThreadLine { thread_idx: 0, .. })
    ));
    assert_eq!(app.diff_state.current_file_idx, 1);

    app.toggle_reviewed();

    assert!(!app.session.is_file_reviewed(&PathBuf::from("a.rs")));
    assert!(app.session.is_file_reviewed(&PathBuf::from("b.rs")));
}

#[test]
fn should_rebuild_single_file_annotations_when_navigating_to_outdated_remote_comment() {
    use crate::forge::remote_comments::{
        PrCommentsVisibility, RemoteCommentSide, RemoteReviewComment, RemoteReviewThread,
    };

    let files = vec![
        make_file_with_hunks("a.rs", vec![make_hunk(1, 1)]),
        make_file_with_hunks("b.rs", vec![make_hunk(1, 2)]),
    ];
    let mut app = build_app_with_files(files, 10);
    app.is_single_file_view = true;
    app.diff_state.current_file_idx = 0;
    app.session.remote_comments_visibility = PrCommentsVisibility::All;
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "T1".into(),
        path: "b.rs".into(),
        line: None,
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: true,
        comments: vec![RemoteReviewComment {
            id: "C1".into(),
            author: Some("alice".into()),
            body: "outdated-thread".into(),
            url: "https://example.com/c1".into(),
            ..Default::default()
        }],
    }];
    app.rebuild_annotations();
    app.diff_state.cursor_line = 0;

    app.next_comment();

    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::RemoteThreadLine { thread_idx: 0, .. })
    ));
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert!(
        app.line_annotations
            .iter()
            .any(|line| { matches!(line, AnnotatedLine::DiffLine { file_idx: 1, .. }) })
    );
    assert!(
        !app.line_annotations
            .iter()
            .any(|line| { matches!(line, AnnotatedLine::DiffLine { file_idx: 0, .. }) })
    );
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn total_lines_must_match_annotations_with_eof_gaps() {
    // Multiple files, each with EOF gaps of different sizes
    let files = vec![
        make_file_with_hunks("a.rs", vec![make_hunk(10, 5)]), // gap before (9) + gap after
        make_file_with_hunks("b.rs", vec![make_hunk(1, 5), make_hunk(30, 5)]), // between gap + EOF gap
        make_file_with_hunks("c.rs", vec![make_hunk(1, 100)]), // no EOF gap (hunk covers all)
    ];
    let app = build_app_with_files(files, 100);

    assert_eq!(
        app.total_lines(),
        app.line_annotations.len(),
        "total_lines() must equal line_annotations.len()\n\
             total_lines={}, annotations={}",
        app.total_lines(),
        app.line_annotations.len()
    );
}

#[test]
fn should_not_show_eof_gap_for_deleted_files() {
    // given: a deleted file with hunks (old-side content)
    let hunks = vec![make_hunk(1, 5)];
    let content_hash = DiffFile::compute_content_hash(&hunks);
    let file = DiffFile {
        old_path: Some(PathBuf::from("deleted.rs")),
        new_path: None,
        status: FileStatus::Deleted,
        hunks,
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash,
    };
    let app = build_app_with_files(vec![file], 100);
    let eof_gap_id = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    // then: no EOF expander for deleted files
    let expander_count = app
        .line_annotations
        .iter()
        .filter(|a| matches!(a, AnnotatedLine::Expander { gap_id: g, .. } if *g == eof_gap_id))
        .count();
    assert_eq!(
        expander_count, 0,
        "deleted files should not have EOF expander"
    );

    // and: total_lines must match annotations
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

/// A hunk whose new-side numbering is offset from the old side, so a jump
/// that picks the wrong side lands on a different row.
fn make_shifted_hunk(new_start: u32, count: u32, shift: u32) -> DiffHunk {
    let lines = (0..count)
        .map(|i| DiffLine {
            origin: LineOrigin::Context,
            content: format!("hunk line {}", new_start + i),
            old_lineno: Some(new_start + i + shift),
            new_lineno: Some(new_start + i),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        })
        .collect();
    DiffHunk {
        header: format!("@@ -{},{count} +{new_start},{count} @@", new_start + shift),
        lines,
        old_start: new_start + shift,
        old_count: count,
        new_start,
        new_count: count,
    }
}

#[test]
fn should_defer_start_line_until_the_viewport_is_measured() {
    // given: `--line 30` queued before any render has measured the viewport
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 60)]);
    let mut app = build_app_with_files(vec![file], 60);
    app.pending_start_line = Some(30);
    app.diff_state.viewport_height = 0;

    // when: applied before the first render
    // then: nothing moves and the request stays queued
    assert!(!app.apply_pending_start_line());
    assert_eq!(app.pending_start_line, Some(30));

    // when: a render has set the viewport height
    app.diff_state.viewport_height = 20;
    assert!(app.apply_pending_start_line());

    // then: the cursor is on line 30 and the request was consumed
    assert_eq!(cursor_new_lineno(&app), Some(30));
    assert_eq!(app.pending_start_line, None);
    assert!(!app.apply_pending_start_line());
}

#[test]
fn should_center_the_start_line_in_the_viewport() {
    // given: a 60-line file and a 20-row viewport
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 60)]);
    let mut app = build_app_with_files(vec![file], 60);
    app.pending_start_line = Some(30);
    app.diff_state.viewport_height = 20;

    // when
    assert!(app.apply_pending_start_line());

    // then: the cursor row sits half a viewport below the top
    let cursor = app.diff_state.cursor_line;
    assert_eq!(cursor - app.diff_state.scroll_offset, 10);
}

#[test]
fn should_resolve_the_start_line_on_the_new_side() {
    // given: new-side lines 1..=60 are old-side lines 41..=100
    let file = make_file_with_hunks("test.rs", vec![make_shifted_hunk(1, 60, 40)]);
    let mut app = build_app_with_files(vec![file], 100);
    app.pending_start_line = Some(45);
    app.diff_state.viewport_height = 20;

    // when
    assert!(app.apply_pending_start_line());

    // then: new-side line 45, not old-side line 45 (new-side line 5)
    assert_eq!(cursor_new_lineno(&app), Some(45));
}

#[test]
fn should_defer_start_line_while_a_modal_is_open() {
    // given: the commit selector is open
    let file = make_file_with_hunks("test.rs", vec![make_hunk(1, 60)]);
    let mut app = build_app_with_files(vec![file], 60);
    app.pending_start_line = Some(12);
    app.diff_state.viewport_height = 20;
    app.input_mode = InputMode::CommitSelect;

    // then: the request waits
    assert!(!app.apply_pending_start_line());
    assert_eq!(app.pending_start_line, Some(12));

    // when: the modal closes
    app.input_mode = InputMode::Normal;

    // then: the jump applies
    assert!(app.apply_pending_start_line());
    assert_eq!(cursor_new_lineno(&app), Some(12));
}

#[test]
fn should_defer_start_line_while_there_are_no_annotations() {
    // given: a measured viewport but no diff rows yet
    let mut app = build_app_with_files(Vec::new(), 0);
    app.pending_start_line = Some(5);
    app.diff_state.viewport_height = 20;

    // then: no jump, and the request is kept for when rows exist
    assert!(!app.apply_pending_start_line());
    assert_eq!(app.pending_start_line, Some(5));
}

fn remote_thread_at(
    path: &str,
    line: u32,
    side: crate::forge::remote_comments::RemoteCommentSide,
) -> crate::forge::remote_comments::RemoteReviewThread {
    use crate::forge::remote_comments::{RemoteReviewComment, RemoteReviewThread};
    RemoteReviewThread {
        id: format!("T{line}"),
        path: path.into(),
        line: Some(line),
        side,
        is_resolved: false,
        is_outdated: false,
        comments: vec![RemoteReviewComment {
            id: format!("C{line}"),
            author: Some("alice".into()),
            body: "first\nsecond".into(),
            url: "https://example.com/c".into(),
            ..Default::default()
        }],
    }
}

/// Indices of the annotations that belong to remote thread `thread_idx`.
fn remote_thread_rows(app: &App, thread_idx: usize) -> Vec<usize> {
    app.line_annotations
        .iter()
        .enumerate()
        .filter(|(_, a)| {
            matches!(a, AnnotatedLine::RemoteThreadLine { thread_idx: t, .. } if *t == thread_idx)
        })
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn should_render_remote_thread_outside_hunks_under_file_header() {
    // Regression for #823: a forge comment on line 40, outside the only hunk
    // (42..=46), had no row to attach to and never rendered.
    use crate::forge::remote_comments::{PrCommentsVisibility, RemoteCommentSide};

    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let file = make_file_with_hunks("a.rs", vec![make_hunk(42, 5)]);
        let mut app = build_app_with_files(vec![file], 60);
        app.sync_viewport_width(80);
        app.diff_view_mode = mode;
        app.session.remote_comments_visibility = PrCommentsVisibility::All;
        app.forge_review_threads = vec![remote_thread_at("a.rs", 40, RemoteCommentSide::Right)];
        app.rebuild_annotations();

        // header + 2 body lines + footer
        let rows = remote_thread_rows(&app, 0);
        assert_eq!(rows.len(), 4, "{mode:?}: thread should render once");
        let header = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::FileHeader { file_idx: 0 }))
            .unwrap();
        assert_eq!(
            rows,
            (header + 1..header + 5).collect::<Vec<_>>(),
            "{mode:?}: thread sits under the header"
        );
        assert_eq!(app.total_lines(), app.line_annotations.len(), "{mode:?}");

        // Expanding the gap must not render the thread a second time.
        app.expand_gap(
            GapId {
                file_idx: 0,
                hunk_idx: 0,
            },
            ExpandDirection::Up,
            None,
        )
        .unwrap();
        assert_eq!(remote_thread_rows(&app, 0).len(), 4, "{mode:?}");
        assert_eq!(app.total_lines(), app.line_annotations.len(), "{mode:?}");

        // `:comments hide` still hides it.
        app.set_remote_comments_visibility(PrCommentsVisibility::Hide);
        assert!(remote_thread_rows(&app, 0).is_empty(), "{mode:?}");
        assert_eq!(app.total_lines(), app.line_annotations.len(), "{mode:?}");
    }
}

#[test]
fn should_render_remote_thread_inside_hunk_only_at_its_row() {
    use crate::forge::remote_comments::RemoteCommentSide;

    for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
        let file = make_file_with_hunks("a.rs", vec![make_hunk(42, 5)]);
        let mut app = build_app_with_files(vec![file], 60);
        app.sync_viewport_width(80);
        app.diff_view_mode = mode;
        app.forge_review_threads = vec![remote_thread_at("a.rs", 44, RemoteCommentSide::Right)];
        app.rebuild_annotations();

        let rows = remote_thread_rows(&app, 0);
        assert_eq!(rows.len(), 4, "{mode:?}: thread should render once");
        let hunk_header = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::HunkHeader { .. }))
            .unwrap();
        assert!(rows[0] > hunk_header, "{mode:?}: thread stays in the hunk");
        assert_eq!(app.total_lines(), app.line_annotations.len(), "{mode:?}");
    }
}

#[test]
fn should_render_old_side_thread_on_context_line_once_in_each_view() {
    // Both views anchor old-side threads on context rows (a context row
    // exists on both sides), so neither falls back to the file header.
    use crate::forge::remote_comments::RemoteCommentSide;

    for (mode, under_header) in [
        (DiffViewMode::Unified, false),
        (DiffViewMode::SideBySide, false),
    ] {
        let file = make_file_with_hunks("a.rs", vec![make_hunk(42, 5)]);
        let mut app = build_app_with_files(vec![file], 60);
        app.sync_viewport_width(80);
        app.diff_view_mode = mode;
        app.forge_review_threads = vec![remote_thread_at("a.rs", 44, RemoteCommentSide::Left)];
        app.rebuild_annotations();

        let rows = remote_thread_rows(&app, 0);
        assert_eq!(rows.len(), 4, "{mode:?}: thread should render once");
        let hunk_header = app
            .line_annotations
            .iter()
            .position(|a| matches!(a, AnnotatedLine::HunkHeader { .. }))
            .unwrap();
        assert_eq!(rows[0] < hunk_header, under_header, "{mode:?}");
        assert_eq!(app.total_lines(), app.line_annotations.len(), "{mode:?}");
    }
}

#[test]
fn should_not_panic_jumping_into_hidden_gap_of_collapsed_reviewed_file() {
    // The gap's top half is already expanded, so reaching line 10 needs zero
    // further lines; the reviewed file hides that expansion from the cursor.
    let file = make_file_with_hunks("test.rs", vec![make_hunk(51, 5)]);
    let mut app = build_app_with_files(vec![file], 100);
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    app.expand_gap(gap_id.clone(), ExpandDirection::Down, Some(20))
        .unwrap();
    app.toggle_reviewed();
    let before = app.expanded_top.get(&gap_id).map_or(0, |v| v.len());

    app.go_to_source_line(10, LineSide::New);

    assert_eq!(app.expanded_top.get(&gap_id).map_or(0, |v| v.len()), before);
    assert!(!app.expanded_bottom.contains_key(&gap_id));
}

fn collapsed_hunk_app(file_count: usize) -> App {
    let files = (0..file_count)
        .map(|i| {
            make_file_with_hunks(
                &format!("f{i}.rs"),
                vec![make_hunk(1, 5), make_hunk(50, 5), make_hunk(90, 5)],
            )
        })
        .collect();
    build_app_with_files(files, 200)
}

fn expanded_len(app: &App, hunk_idx: usize) -> usize {
    let gap = GapId {
        file_idx: 0,
        hunk_idx,
    };
    app.expanded_top.get(&gap).map_or(0, |v| v.len())
        + app.expanded_bottom.get(&gap).map_or(0, |v| v.len())
}

fn mark_hunk_reviewed(app: &mut App, hunk_idx: usize) {
    app.diff_state.cursor_line = app
        .line_annotations
        .iter()
        .position(|l| {
            matches!(l, AnnotatedLine::HunkHeader { file_idx: 0, hunk_idx: h } if *h == hunk_idx)
        })
        .unwrap();
    app.toggle_hunk_reviewed();
    assert!(app.should_collapse_hunk(0, hunk_idx));
    app.diff_state.cursor_line = 0;
    app.diff_state.current_file_idx = 0;
}

#[test]
fn goto_line_skips_gap_in_collapsed_reviewed_file() {
    let mut app = collapsed_hunk_app(1);
    app.toggle_reviewed();
    assert!(app.should_collapse_file(0));
    app.go_to_source_line(20, LineSide::New);
    assert_eq!(expanded_len(&app, 1), 0);
}

fn expanded_halves(app: &App, hunk_idx: usize) -> (usize, usize) {
    let gap = GapId {
        file_idx: 0,
        hunk_idx,
    };
    (
        app.expanded_top.get(&gap).map_or(0, |v| v.len()),
        app.expanded_bottom.get(&gap).map_or(0, |v| v.len()),
    )
}

#[test]
fn goto_line_expands_down_into_gap_above_a_reviewed_hunk() {
    let mut app = collapsed_hunk_app(1);
    mark_hunk_reviewed(&mut app, 1);
    // gap 1 (lines 6..=49) sits above reviewed hunk 1: only its `↓` is shown.
    app.diff_state.cursor_line = app.line_annotations.len() - 1;
    app.go_to_source_line(20, LineSide::New);
    assert_eq!(expanded_halves(&app, 1), (15, 0));
}

#[test]
fn goto_line_expands_up_into_gap_below_a_reviewed_hunk() {
    let mut app = collapsed_hunk_app(1);
    mark_hunk_reviewed(&mut app, 1);
    // gap 2 (lines 55..=89) sits below reviewed hunk 1: only its `↑` is shown.
    app.go_to_source_line(70, LineSide::New);
    assert_eq!(expanded_halves(&app, 2), (0, 20));
}

fn gap_annotations(app: &App, hunk_idx: usize) -> Vec<AnnotatedLine> {
    let gap_id = GapId {
        file_idx: 0,
        hunk_idx,
    };
    app.line_annotations
        .iter()
        .filter(|annotation| {
            matches!(
                annotation,
                AnnotatedLine::Expander { gap_id: g, .. }
                | AnnotatedLine::HiddenLines { gap_id: g, .. }
                | AnnotatedLine::ExpandedContext { gap_id: g, .. } if *g == gap_id
            )
        })
        .cloned()
        .collect()
}

fn expander_row(hunk_idx: usize, direction: ExpandDirection) -> AnnotatedLine {
    AnnotatedLine::Expander {
        gap_id: GapId {
            file_idx: 0,
            hunk_idx,
        },
        direction,
    }
}

fn hidden_row(hunk_idx: usize, count: usize) -> AnnotatedLine {
    AnnotatedLine::HiddenLines {
        gap_id: GapId {
            file_idx: 0,
            hunk_idx,
        },
        count,
    }
}

fn context_row(hunk_idx: usize, line_idx: usize) -> AnnotatedLine {
    AnnotatedLine::ExpandedContext {
        gap_id: GapId {
            file_idx: 0,
            hunk_idx,
        },
        line_idx,
    }
}

#[test]
fn should_keep_up_expander_below_a_reviewed_hunk() {
    // given - hunks at 1, 50 and 90 of a 200-line file
    let mut app = collapsed_hunk_app(1);
    // when
    mark_hunk_reviewed(&mut app, 0);
    // then - the gap keeps hunk 1's `↑`, drops reviewed hunk 0's `↓`
    assert_eq!(
        gap_annotations(&app, 1),
        vec![hidden_row(1, 44), expander_row(1, ExpandDirection::Up)]
    );
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn should_keep_down_expander_above_a_reviewed_hunk() {
    let mut app = collapsed_hunk_app(1);
    mark_hunk_reviewed(&mut app, 1);
    assert_eq!(
        gap_annotations(&app, 1),
        vec![expander_row(1, ExpandDirection::Down), hidden_row(1, 44)]
    );
    assert_eq!(
        gap_annotations(&app, 2),
        vec![hidden_row(2, 35), expander_row(2, ExpandDirection::Up)]
    );
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn should_hide_gap_between_two_reviewed_hunks() {
    let mut app = collapsed_hunk_app(1);
    mark_hunk_reviewed(&mut app, 0);
    mark_hunk_reviewed(&mut app, 1);
    assert_eq!(gap_annotations(&app, 1), vec![]);
    assert_eq!(
        gap_annotations(&app, 2),
        vec![hidden_row(2, 35), expander_row(2, ExpandDirection::Up)]
    );
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn should_hide_eof_gap_below_a_reviewed_last_hunk() {
    let mut app = collapsed_hunk_app(1);
    assert_eq!(
        gap_annotations(&app, 3),
        vec![expander_row(3, ExpandDirection::Down), hidden_row(3, 106)]
    );
    mark_hunk_reviewed(&mut app, 2);
    assert_eq!(gap_annotations(&app, 3), vec![]);
    assert_eq!(
        gap_annotations(&app, 2),
        vec![expander_row(2, ExpandDirection::Down), hidden_row(2, 35)]
    );
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn should_keep_expanded_context_beside_a_reviewed_hunk() {
    // given - both halves of gap 1 partly expanded
    let mut app = collapsed_hunk_app(1);
    let gap = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(gap.clone(), ExpandDirection::Down, Some(3))
        .unwrap();
    app.expand_gap(gap, ExpandDirection::Up, Some(4)).unwrap();
    // when
    mark_hunk_reviewed(&mut app, 0);
    // then - loaded lines stay, so the hidden count still adds up
    let mut expected: Vec<_> = (0..3).map(|idx| context_row(1, idx)).collect();
    expected.extend([hidden_row(1, 37), expander_row(1, ExpandDirection::Up)]);
    expected.extend((3..7).map(|idx| context_row(1, idx)));
    assert_eq!(gap_annotations(&app, 1), expected);
    assert_eq!(app.total_lines(), app.line_annotations.len());
}

#[test]
fn goto_line_skips_eof_gap_after_a_reviewed_last_hunk() {
    let mut app = collapsed_hunk_app(1);
    mark_hunk_reviewed(&mut app, 2);
    app.go_to_source_line(150, LineSide::New); // EOF gap of 200-line file
    assert_eq!(expanded_len(&app, 3), 0);
}

#[test]
fn goto_line_still_expands_gap_beside_unreviewed_hunks() {
    let mut app = collapsed_hunk_app(1);
    mark_hunk_reviewed(&mut app, 0);
    app.go_to_source_line(70, LineSide::New);
    assert!(expanded_len(&app, 2) > 0);
}

#[test]
fn expand_gap_down_and_up_reveal_exactly_the_requested_count() {
    let mut app = collapsed_hunk_app(1);
    let gap = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(gap.clone(), ExpandDirection::Down, Some(3))
        .unwrap();
    assert_eq!(app.expanded_top[&gap].len(), 3);
    app.expand_gap(gap.clone(), ExpandDirection::Up, Some(4))
        .unwrap();
    assert_eq!(app.expanded_bottom[&gap].len(), 4);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn expand_gap_count_beyond_u32_expands_whole_gap_without_panicking() {
    let mut app = collapsed_hunk_app(1);
    let gap = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(
        gap.clone(),
        ExpandDirection::Down,
        Some(u32::MAX as usize + 1),
    )
    .unwrap();
    assert_eq!(app.expanded_top[&gap].len(), 44);
}

// ---- advance_on_reviewed (#575) -------------------------------------------

fn advance_app(paths: &[&str], hunks_per_file: usize) -> App {
    let files = paths
        .iter()
        .map(|path| {
            let hunks = (0..hunks_per_file)
                .map(|i| make_hunk(1 + 10 * i as u32, 3))
                .collect();
            make_file_with_hunks(path, hunks)
        })
        .collect();
    let mut app = build_app_with_files(files, 40);
    app.advance_on_reviewed = true;
    app
}

/// Whether the cursor sits inside `file_idx`'s rows.
fn cursor_in_file(app: &App, file_idx: usize) -> bool {
    let start = app.calculate_file_scroll_offset(file_idx);
    let end = app.calculate_file_scroll_offset(file_idx + 1);
    (start..end).contains(&app.diff_state.cursor_line)
}

#[test]
fn should_advance_to_next_file_after_marking_reviewed() {
    let mut app = advance_app(&["a.rs", "b.rs", "c.rs"], 1);
    app.jump_to_file(0);

    app.toggle_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 1);
    assert!(cursor_in_file(&app, 1));
}

#[test]
fn should_skip_reviewed_files_when_advancing() {
    let mut app = advance_app(&["a.rs", "b.rs", "c.rs"], 1);
    app.toggle_reviewed_for_file_idx(1, false);
    app.jump_to_file(0);

    app.toggle_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 2);
    assert!(cursor_in_file(&app, 2));
}

#[test]
fn should_wrap_to_first_unreviewed_file_when_advancing() {
    let mut app = advance_app(&["a.rs", "b.rs", "c.rs"], 1);
    app.jump_to_file(2);

    app.toggle_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 0);
    assert!(cursor_in_file(&app, 0));
}

#[test]
fn should_stay_on_file_when_unmarking_with_advance_on() {
    let mut app = advance_app(&["a.rs", "b.rs"], 1);
    app.toggle_reviewed_for_file_idx(0, false);
    app.jump_to_file(0);

    app.toggle_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 0);
    assert_eq!(
        app.diff_state.cursor_line,
        app.calculate_file_scroll_offset(0)
    );
}

#[test]
fn should_stay_on_file_after_marking_reviewed_by_default() {
    let mut app = advance_app(&["a.rs", "b.rs"], 1);
    app.advance_on_reviewed = false;
    app.jump_to_file(0);

    app.toggle_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 0);
    assert_eq!(
        app.diff_state.cursor_line,
        app.calculate_file_scroll_offset(0)
    );
}

#[test]
fn should_advance_to_next_hunk_after_marking_hunk_reviewed() {
    let mut app = advance_app(&["a.rs"], 2);
    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");

    app.toggle_hunk_reviewed();

    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(0, 1).unwrap()
    );
}

#[test]
fn should_advance_into_next_file_after_last_hunk_reviewed() {
    let mut app = advance_app(&["a.rs", "b.rs"], 2);
    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");
    app.toggle_hunk_reviewed();
    app.diff_state.cursor_line = app.hunk_header_line(0, 1).expect("missing hunk header");

    app.toggle_hunk_reviewed();

    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(1, 0).unwrap()
    );
    assert_eq!(app.diff_state.current_file_idx, 1);
}

#[test]
fn should_stay_on_hunk_after_marking_reviewed_by_default() {
    let mut app = advance_app(&["a.rs"], 2);
    app.advance_on_reviewed = false;
    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");

    app.toggle_hunk_reviewed();

    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(0, 0).unwrap()
    );
}

#[test]
fn should_stay_on_last_hunk_at_end_of_review() {
    let mut app = advance_app(&["a.rs", "b.rs"], 1);
    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");
    app.toggle_hunk_reviewed();
    app.diff_state.cursor_line = app.hunk_header_line(1, 0).expect("missing hunk header");

    app.toggle_hunk_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(1, 0).unwrap()
    );
}

fn single_file_advance_app(paths: &[&str], hunks_per_file: usize) -> App {
    let mut app = advance_app(paths, hunks_per_file);
    app.is_single_file_view = true;
    app.jump_to_file(0);
    app
}

#[test]
fn should_advance_into_next_file_after_last_hunk_reviewed_in_single_file_view() {
    let mut app = single_file_advance_app(&["a.rs", "b.rs"], 2);
    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");
    app.toggle_hunk_reviewed();
    app.diff_state.cursor_line = app.hunk_header_line(0, 1).expect("missing hunk header");

    app.toggle_hunk_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(1, 0)
            .expect("next file's hunks are not drawn")
    );
}

#[test]
fn should_advance_to_next_file_after_marking_reviewed_in_single_file_view() {
    let mut app = single_file_advance_app(&["a.rs", "b.rs"], 1);

    app.toggle_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 1);
    assert!(app.hunk_header_line(1, 0).is_some());
    assert!(app.hunk_header_line(0, 0).is_none());
}

#[test]
fn should_stay_on_last_hunk_at_end_of_review_in_single_file_view() {
    let mut app = single_file_advance_app(&["a.rs", "b.rs"], 1);
    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk header");
    app.toggle_hunk_reviewed();
    app.diff_state.cursor_line = app.hunk_header_line(1, 0).expect("missing hunk header");

    app.toggle_hunk_reviewed();

    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(1, 0).unwrap()
    );
}

// ---- zero-count hunk sides (audit finding T2-4) ---------------------------------------------

fn deletion_hunk(old_start: u32, old_count: u32, new_start: u32) -> DiffHunk {
    let lines = (0..old_count)
        .map(|i| DiffLine {
            origin: LineOrigin::Deletion,
            content: format!("old line {}", old_start + i),
            old_lineno: Some(old_start + i),
            new_lineno: None,
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        })
        .collect();
    DiffHunk {
        header: format!("@@ -{old_start},{old_count} +{new_start},0 @@"),
        lines,
        old_start,
        old_count,
        new_start,
        new_count: 0,
    }
}

fn addition_hunk(old_start: u32, new_start: u32, new_count: u32) -> DiffHunk {
    let lines = (0..new_count)
        .map(|i| DiffLine {
            origin: LineOrigin::Addition,
            content: format!("new line {}", new_start + i),
            old_lineno: None,
            new_lineno: Some(new_start + i),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        })
        .collect();
    DiffHunk {
        header: format!("@@ -{old_start},0 +{new_start},{new_count} @@"),
        lines,
        old_start,
        old_count: 0,
        new_start,
        new_count,
    }
}

fn context_hunk(old_start: u32, new_start: u32, count: u32) -> DiffHunk {
    let lines = (0..count)
        .map(|i| DiffLine {
            origin: LineOrigin::Context,
            content: format!("new line {}", new_start + i),
            old_lineno: Some(old_start + i),
            new_lineno: Some(new_start + i),
            raw_content: None,
            highlighted_spans: None,
            stage: None,
        })
        .collect();
    DiffHunk {
        header: format!("@@ -{old_start},{count} +{new_start},{count} @@"),
        lines,
        old_start,
        old_count: count,
        new_start,
        new_count: count,
    }
}

#[test]
fn zero_new_count_deletion_hunk_gaps_use_new_side_coordinates() {
    // 10-line file with old line 3 deleted under -U0: `@@ -3 +2,0 @@`, new file 9 lines.
    let file = make_file_with_hunks("a.txt", vec![deletion_hunk(3, 1, 2)]);
    let mut app = build_app_with_files(vec![file], 9);
    let pre = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    assert_eq!(
        app.gap_size(&pre),
        Some(2),
        "new lines 1..2 precede the deletion"
    );
    assert_eq!(
        app.gap_size(&eof),
        Some(7),
        "new lines 3..9 follow the deletion"
    );

    app.expand_gap(eof.clone(), ExpandDirection::Down, None)
        .unwrap();
    let eof_rows: Vec<_> = (0..7)
        .map(|i| {
            let line = app.get_expanded_line(&eof, i).expect("EOF row");
            (line.content.clone(), line.new_lineno, line.old_lineno)
        })
        .collect();
    assert_eq!(
        eof_rows,
        (3..=9)
            .map(|n| (format!("line {n}"), Some(n), Some(n + 1)))
            .collect::<Vec<_>>()
    );

    app.expand_gap(pre.clone(), ExpandDirection::Down, None)
        .unwrap();
    let pre_rows: Vec<_> = (0..2)
        .map(|i| {
            let line = app.get_expanded_line(&pre, i).expect("pre-hunk row");
            (line.content.clone(), line.new_lineno, line.old_lineno)
        })
        .collect();
    assert_eq!(
        pre_rows,
        (1..=2)
            .map(|n| (format!("line {n}"), Some(n), Some(n)))
            .collect::<Vec<_>>()
    );
}

#[test]
fn emptied_file_truncated_to_zero_lines_has_no_eof_gap() {
    // 10-line file truncated to empty: `@@ -1,10 +0,0 @@`, new file has 0 lines.
    let file = make_file_with_hunks("a.txt", vec![deletion_hunk(1, 10, 0)]);
    let app = build_app_with_files(vec![file], 0);
    let pre = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    assert_eq!(app.gap_size(&pre), Some(0));
    assert_eq!(app.gap_size(&eof), Some(0));
    let has_gap_rows = app.line_annotations.iter().any(|annotation| {
        matches!(
            annotation,
            AnnotatedLine::Expander { .. } | AnnotatedLine::HiddenLines { .. }
        )
    });
    assert!(!has_gap_rows, "no new-side lines exist to expand");
}

#[test]
fn zero_new_count_top_of_file_deletion_hunk_expands_all_new_lines() {
    // Old line 1 deleted under -U0: `@@ -1 +0,0 @@`, new file 9 lines.
    let file = make_file_with_hunks("a.txt", vec![deletion_hunk(1, 1, 0)]);
    let mut app = build_app_with_files(vec![file], 9);
    let pre = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    assert_eq!(app.gap_size(&pre), Some(0));
    assert_eq!(app.gap_size(&eof), Some(9));

    app.expand_gap(eof.clone(), ExpandDirection::Down, None)
        .unwrap();
    let first = app.get_expanded_line(&eof, 0).expect("first row");
    assert_eq!(
        (first.content.as_str(), first.new_lineno, first.old_lineno),
        ("line 1", Some(1), Some(2))
    );
    let last = app.get_expanded_line(&eof, 8).expect("last row");
    assert_eq!(
        (last.content.as_str(), last.new_lineno, last.old_lineno),
        ("line 9", Some(9), Some(10))
    );
    assert!(app.get_expanded_line(&eof, 9).is_none());
}

#[test]
fn zero_old_count_addition_hunk_gaps_use_old_side_coordinates() {
    // 10-line file with a line inserted after old line 2: `@@ -2,0 +3,1 @@`, new file 11 lines.
    let file = make_file_with_hunks("a.txt", vec![addition_hunk(2, 3, 1)]);
    let mut app = build_app_with_files(vec![file], 11);
    let pre = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    assert_eq!(
        app.gap_size(&pre),
        Some(2),
        "new lines 1..2 precede the addition"
    );
    assert_eq!(
        app.gap_size(&eof),
        Some(8),
        "new lines 4..11 follow the addition"
    );
    assert_eq!(
        app.find_gap_containing_lineno(0, 2, LineSide::Old),
        Some(pre.clone())
    );
    assert_eq!(
        app.find_gap_containing_lineno(0, 3, LineSide::Old),
        Some(eof.clone())
    );
    assert_eq!(app.find_gap_containing_lineno(0, 11, LineSide::Old), None);

    app.go_to_source_line(2, LineSide::Old);
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::ExpandedContext { gap_id, .. }) if *gap_id == pre
    ));
    let line = app.get_expanded_line(&pre, 1).expect("old line 2 expanded");
    assert_eq!(
        (line.content.as_str(), line.new_lineno, line.old_lineno),
        ("line 2", Some(2), Some(2))
    );
}

#[test]
fn zero_new_count_deletion_hunk_goto_old_eof_line_expands_with_old_offset() {
    let file = make_file_with_hunks("a.txt", vec![deletion_hunk(3, 1, 2)]);
    let mut app = build_app_with_files(vec![file], 9);
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    app.go_to_source_line(10, LineSide::Old);

    assert_eq!(app.gap_size(&eof), Some(7));
    let rows: Vec<_> = (0..7)
        .map(|i| {
            let line = app.get_expanded_line(&eof, i).expect("EOF row");
            (line.content.clone(), line.new_lineno, line.old_lineno)
        })
        .collect();
    assert_eq!(
        rows.last().map(|(c, n, o)| (c.as_str(), *n, *o)),
        Some(("line 9", Some(9), Some(10)))
    );
    match app.line_annotations.get(app.diff_state.cursor_line) {
        Some(AnnotatedLine::ExpandedContext { gap_id, line_idx }) => {
            assert_eq!(*gap_id, eof);
            let line = app.get_expanded_line(gap_id, *line_idx).unwrap();
            assert_eq!((line.new_lineno, line.old_lineno), (Some(9), Some(10)));
        }
        other => panic!("cursor not on expanded EOF context: {other:?}"),
    }
}

#[test]
fn gap_after_zero_new_count_hunk_uses_new_start_plus_one() {
    // 12-line old file: delete old line 3 (`@@ -3 +2,0 @@`), second hunk old 10..11 -> new 9..10.
    let file = make_file_with_hunks(
        "a.txt",
        vec![deletion_hunk(3, 1, 2), context_hunk(10, 9, 2)],
    );
    let mut app = build_app_with_files(vec![file], 11);
    let between = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 2,
    };

    assert_eq!(
        app.gap_size(&between),
        Some(6),
        "new lines 3..8 sit between the hunks"
    );
    assert_eq!(
        app.gap_size(&eof),
        Some(1),
        "new line 11 follows the second hunk"
    );

    app.expand_gap(between.clone(), ExpandDirection::Down, None)
        .unwrap();
    let rows: Vec<_> = (0..6)
        .map(|i| {
            let line = app.get_expanded_line(&between, i).expect("gap row");
            (line.content.clone(), line.new_lineno, line.old_lineno)
        })
        .collect();
    assert_eq!(
        rows.first().map(|(c, n, o)| (c.as_str(), *n, *o)),
        Some(("line 3", Some(3), Some(4)))
    );
    assert_eq!(
        rows.last().map(|(c, n, o)| (c.as_str(), *n, *o)),
        Some(("line 8", Some(8), Some(9)))
    );
}

#[test]
fn zero_old_count_addition_hunk_old_side_gaps_surround_old_start() {
    // Old 10-line file: insert 2 lines after old line 2 (`@@ -2,0 +3,2 @@`);
    // second hunk old 8..9 -> new 10..11. New file has 12 lines.
    let file = make_file_with_hunks(
        "a.txt",
        vec![addition_hunk(2, 3, 2), context_hunk(8, 10, 2)],
    );
    let mut app = build_app_with_files(vec![file], 12);
    let pre = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    let between = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 2,
    };

    assert_eq!(app.gap_size(&pre), Some(2));
    assert_eq!(app.gap_size(&between), Some(5));
    assert_eq!(app.gap_size(&eof), Some(1));
    assert_eq!(
        app.find_gap_containing_lineno(0, 2, LineSide::Old),
        Some(pre)
    );
    assert_eq!(
        app.find_gap_containing_lineno(0, 3, LineSide::Old),
        Some(between.clone())
    );
    assert_eq!(
        app.find_gap_containing_lineno(0, 10, LineSide::Old),
        Some(eof)
    );
    assert_eq!(app.find_gap_containing_lineno(0, 11, LineSide::Old), None);

    app.go_to_source_line(3, LineSide::Old);
    let line = app
        .get_expanded_line(&between, 0)
        .expect("old line 3 expanded");
    assert_eq!(
        (line.content.as_str(), line.new_lineno, line.old_lineno),
        ("line 5", Some(5), Some(3))
    );
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(AnnotatedLine::ExpandedContext { gap_id, .. }) if *gap_id == between
    ));
}

#[test]
fn zero_new_count_deletion_hunk_new_side_gaps_and_jumps() {
    // 10-line file with old line 3 deleted under -U0: `@@ -3 +2,0 @@`, new file 9 lines.
    // New line 2 sits in the 2-line pre-gap; new lines 3..9 sit in the 7-line EOF gap.
    let file = make_file_with_hunks("a.txt", vec![deletion_hunk(3, 1, 2)]);
    let mut app = build_app_with_files(vec![file], 9);
    let pre = GapId {
        file_idx: 0,
        hunk_idx: 0,
    };
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    assert_eq!(
        app.find_gap_containing_lineno(0, 1, LineSide::New),
        Some(pre.clone())
    );
    assert_eq!(
        app.find_gap_containing_lineno(0, 2, LineSide::New),
        Some(pre.clone())
    );
    assert_eq!(
        app.find_gap_containing_lineno(0, 3, LineSide::New),
        Some(eof.clone())
    );
    assert_eq!(
        app.find_gap_containing_lineno(0, 9, LineSide::New),
        Some(eof.clone())
    );
    assert_eq!(app.find_gap_containing_lineno(0, 10, LineSide::New), None);

    app.go_to_source_line(2, LineSide::New);
    match app.line_annotations.get(app.diff_state.cursor_line) {
        Some(AnnotatedLine::ExpandedContext { gap_id, line_idx }) => {
            assert_eq!(*gap_id, pre);
            let line = app.get_expanded_line(gap_id, *line_idx).unwrap();
            assert_eq!(
                (line.content.as_str(), line.new_lineno, line.old_lineno),
                ("line 2", Some(2), Some(2))
            );
        }
        other => panic!("cursor not on expanded pre-gap context: {other:?}"),
    }
    assert_eq!(app.expanded_top.get(&pre).map(Vec::len), Some(2));
    assert!(!app.expanded_top.contains_key(&eof));
}

#[test]
fn zero_new_count_deletion_hunk_goto_new_eof_line_expands_with_old_offset() {
    // Same `@@ -3 +2,0 @@` hunk; new line 3 is the first EOF-gap line (old line 4).
    let file = make_file_with_hunks("a.txt", vec![deletion_hunk(3, 1, 2)]);
    let mut app = build_app_with_files(vec![file], 9);
    let eof = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };

    app.go_to_source_line(3, LineSide::New);

    match app.line_annotations.get(app.diff_state.cursor_line) {
        Some(AnnotatedLine::ExpandedContext { gap_id, line_idx }) => {
            assert_eq!(*gap_id, eof);
            let line = app.get_expanded_line(gap_id, *line_idx).unwrap();
            assert_eq!(
                (line.content.as_str(), line.new_lineno, line.old_lineno),
                ("line 3", Some(3), Some(4))
            );
        }
        other => panic!("cursor not on expanded EOF context: {other:?}"),
    }
    assert_eq!(app.expanded_top.get(&eof).map(Vec::len), Some(1));
}

// ---- complete_file_on_hunks (#1115) ----------------------------------------

#[test]
fn should_complete_file_when_all_hunks_reviewed() {
    let mut app = advance_app(&["a.rs", "b.rs"], 2);
    app.advance_on_reviewed = false;
    app.complete_file_on_hunks = true;

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk 0");
    app.toggle_hunk_reviewed();
    assert!(!app.session.is_diff_reviewed(&app.diff_files[0]));

    app.diff_state.cursor_line = app.hunk_header_line(0, 1).expect("missing hunk 1");
    app.toggle_hunk_reviewed();
    assert!(app.session.is_diff_reviewed(&app.diff_files[0]));
    assert!(app.should_collapse_file(0));
    assert_eq!(
        app.diff_state.cursor_line,
        app.calculate_file_scroll_offset(0)
    );
}

#[test]
fn should_not_complete_file_when_complete_file_on_hunks_is_false() {
    let mut app = advance_app(&["a.rs"], 1);
    app.advance_on_reviewed = false;
    assert!(!app.complete_file_on_hunks);

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk 0");
    app.toggle_hunk_reviewed();
    assert!(!app.session.is_diff_reviewed(&app.diff_files[0]));
}

#[test]
fn should_complete_file_and_advance_to_next_hunk_when_both_enabled() {
    let mut app = advance_app(&["a.rs", "b.rs"], 2);
    app.complete_file_on_hunks = true;

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk 0");
    app.toggle_hunk_reviewed();
    assert!(!app.session.is_diff_reviewed(&app.diff_files[0]));
    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(0, 1).expect("missing hunk 1")
    );

    app.toggle_hunk_reviewed();
    assert!(app.session.is_diff_reviewed(&app.diff_files[0]));
    assert_eq!(app.diff_state.current_file_idx, 1);
    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(1, 0).expect("missing b.rs hunk 0")
    );
}

#[test]
fn should_not_unmark_already_reviewed_file_when_complete_file_on_hunks() {
    let mut app = advance_app(&["a.rs"], 1);
    app.advance_on_reviewed = false;
    app.complete_file_on_hunks = true;

    app.toggle_reviewed_for_file_idx(0, true);
    assert!(app.session.is_diff_reviewed(&app.diff_files[0]));
    // Expand the reviewed file so its hunk is visible
    app.toggle_file_collapse();
    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk 0");
    app.toggle_hunk_reviewed();

    assert!(app.session.is_diff_reviewed(&app.diff_files[0]));
}

#[test]
fn should_complete_file_and_advance_when_reviewed_files_hidden() {
    let mut app = advance_app(&["a.rs", "b.rs"], 1);
    app.advance_on_reviewed = false;
    app.complete_file_on_hunks = true;
    app.set_show_reviewed(false);

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing hunk 0");
    app.toggle_hunk_reviewed();

    assert!(app.session.is_diff_reviewed(&app.diff_files[0]));
    assert_eq!(app.diff_state.current_file_idx, 1);
}

#[test]
fn should_advance_to_next_hunk_past_binary_file_when_reviewed_files_hidden() {
    let mut app = advance_app(&["a.rs", "b.png", "c.rs"], 1);
    app.diff_files[1].hunks.clear();
    app.diff_files[1].is_binary = true;
    app.complete_file_on_hunks = true;
    app.set_show_reviewed(false);

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing a.rs hunk");
    app.toggle_hunk_reviewed();

    assert!(app.session.is_diff_reviewed(&app.diff_files[0]));
    assert_eq!(
        app.diff_state.current_file_idx, 2,
        "`R` must land on the next unreviewed hunk, not on the binary file"
    );
    assert_eq!(
        app.diff_state.cursor_line,
        app.hunk_header_line(2, 0).expect("missing c.rs hunk")
    );
}

#[test]
fn should_wrap_to_pending_file_when_no_later_hunk_and_reviewed_files_hidden() {
    let mut app = advance_app(&["a.rs", "b.rs"], 1);
    app.complete_file_on_hunks = true;
    app.set_show_reviewed(false);

    app.diff_state.cursor_line = app.hunk_header_line(1, 0).expect("missing b.rs hunk");
    app.toggle_hunk_reviewed();

    assert!(app.session.is_diff_reviewed(&app.diff_files[1]));
    assert_eq!(app.diff_state.current_file_idx, 0);
    assert!(cursor_in_file(&app, 0));
}

#[test]
fn should_sync_tree_selection_when_advancing_to_hunk_in_collapsed_dir() {
    let mut app = advance_app(&["a.rs", "b.png", "sub/c.rs"], 1);
    app.diff_files[1].hunks.clear();
    app.diff_files[1].is_binary = true;
    app.expanded_dirs.remove("sub");
    app.complete_file_on_hunks = true;
    app.set_show_reviewed(false);
    app.file_list_state.select(0);

    app.diff_state.cursor_line = app.hunk_header_line(0, 0).expect("missing a.rs hunk");
    app.toggle_hunk_reviewed();

    assert!(app.session.is_diff_reviewed(&app.diff_files[0]));
    assert_eq!(app.diff_state.current_file_idx, 2);
    let visible = app.build_visible_items();
    let selected_item = &visible[app.file_list_state.selected()];
    assert!(
        matches!(selected_item, FileTreeItem::File { file_idx: 2, .. }),
        "tree selection must point to sub/c.rs, not whatever shifted into index 0 (got {selected_item:?})"
    );
}

#[test]
fn line_counts_survive_sort_and_revision_cycles_and_memoize_failures() {
    let mut app = build_app_with_files(Vec::new(), 0);
    let reads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.vcs = Box::new(MockVcs {
        info: app.vcs_info.clone(),
        total_lines: 20,
        reads: Some(reads.clone()),
    });
    let mut added = make_file_with_hunks("added.rs", vec![make_hunk(1, 4)]);
    added.status = FileStatus::Added;
    let mut commit_message = make_file_with_hunks("Commit Message (onesha)", vec![make_hunk(1, 4)]);
    commit_message.is_commit_message = true;
    app.diff_files = vec![
        make_file_with_hunks("unavailable.rs", vec![make_hunk(1, 4)]),
        added,
        commit_message,
        make_file_with_hunks("modified.rs", vec![make_hunk(1, 4)]),
    ];
    app.diff_source = DiffSource::CommitRange(vec!["all".into()]);

    for revision in ["all", "subset", "all"] {
        app.diff_source = DiffSource::CommitRange(vec![revision.into()]);
        app.diff_files.reverse();
        app.sort_files_by_directory(true);
        app.rebuild_annotations();
        app.toggle_diff_view_mode();
        let idx = app
            .diff_files
            .iter()
            .position(|file| file.display_path() == Path::new("modified.rs"))
            .unwrap();
        assert_eq!(app.file_line_count_cache.get(&idx), Some(&20));
        assert_eq!(app.file_line_count_cache.len(), 1);
    }
    let mut calls = reads.lock().unwrap().clone();
    calls.sort();
    assert_eq!(
        calls,
        [
            "modified.rs",
            "modified.rs",
            "unavailable.rs",
            "unavailable.rs"
        ]
        .map(PathBuf::from)
    );
}

#[test]
fn line_counts_refresh_with_the_worktree() {
    let file = make_file_with_hunks("modified.rs", vec![make_hunk(1, 4)]);
    let mut app = build_app_with_files(vec![file], 20);
    assert_eq!(app.file_line_count_cache.get(&0), Some(&20));
    app.vcs = Box::new(MockVcs {
        info: app.vcs_info.clone(),
        total_lines: 30,
        reads: None,
    });
    app.clear_expanded_gaps();
    app.rebuild_annotations();
    assert_eq!(app.file_line_count_cache.get(&0), Some(&30));
}

#[test]
fn navigation_indexes_follow_expanded_and_collapsed_gaps() {
    use super::navigation_index_tests::assert_navigation_matches_linear_scan;

    let files = vec![
        make_file_with_hunks("a.rs", vec![make_hunk(1, 4), make_hunk(50, 4)]),
        make_file_with_hunks("b.rs", vec![make_hunk(1, 4)]),
    ];
    let mut app = build_app_with_files(files, 54);
    assert_navigation_matches_linear_scan(&mut app);
    let gap = GapId {
        file_idx: 0,
        hunk_idx: 1,
    };
    app.expand_gap(gap.clone(), ExpandDirection::Down, Some(6))
        .unwrap();
    assert_navigation_matches_linear_scan(&mut app);
    app.collapse_gap(gap);
    assert_navigation_matches_linear_scan(&mut app);
}
