use std::path::PathBuf;

use crate::app::{App, DiffSource, InputMode, PullRequestDiffSource, TargetTab};
use crate::forge::remote_comments::{RemoteCommentSide, RemoteReviewComment, RemoteReviewThread};
use crate::forge::traits::{
    ForgeRepository, PrSessionKey, PullRequestCheckStatus, PullRequestDetails, PullRequestInfo,
    PullRequestIssueComment, PullRequestReviewStatus,
};
use crate::model::{DiffFile, FileStatus, ReviewSession, SessionDiffSource};
use crate::theme::Theme;
use crate::vcs::traits::VcsType;
use crate::vcs::{PrNoopVcs, VcsInfo};

#[test]
fn should_export_only_active_remote_threads_on_stdout_write_quit() {
    use crate::handler::{WriteQuitKey, finish_write_quit};

    for (is_resolved, is_outdated) in [(false, false), (true, false), (false, true)] {
        let mut app = build_pr_app();
        app.output_to_stdout = true;
        app.forge_review_threads.push(RemoteReviewThread {
            id: "thread".into(),
            path: "src/lib.rs".into(),
            line: Some(1),
            side: RemoteCommentSide::Right,
            is_resolved,
            is_outdated,
            comments: vec![RemoteReviewComment {
                body: "Please reword this".into(),
                ..Default::default()
            }],
        });

        finish_write_quit(&mut app, WriteQuitKey::Command);

        assert!(app.should_quit);
        if is_resolved || is_outdated {
            assert_eq!(app.pending_stdout_output, None);
        } else {
            assert!(
                app.pending_stdout_output
                    .as_deref()
                    .is_some_and(|output| output.contains("Please reword this"))
            );
        }
    }
}

fn sample_pr_info() -> PullRequestInfo {
    PullRequestInfo {
        details: PullRequestDetails {
            repository: ForgeRepository::github("github.com", "owner", "repo"),
            number: 42,
            title: "Add panel".to_string(),
            url: "https://github.com/owner/repo/pull/42".to_string(),
            state: "OPEN".to_string(),
            is_draft: false,
            author: Some("alice".to_string()),
            head_ref_name: "feature".to_string(),
            base_ref_name: "main".to_string(),
            head_sha: "abc1234567890".to_string(),
            base_sha: "def0987654321".to_string(),
            body: "Ship it".to_string(),
            updated_at: None,
            closed: false,
            merged_at: None,
            diff_start_sha: None,
        },
        review_decision: Some("REVIEW_REQUIRED".to_string()),
        mergeable: Some("MERGEABLE".to_string()),
        merge_state: Some("BLOCKED".to_string()),
        requested_reviewers: vec!["bob".to_string()],
        latest_reviews: vec![PullRequestReviewStatus {
            author: Some("carol".to_string()),
            state: "APPROVED".to_string(),
            submitted_at: None,
        }],
        checks: vec![PullRequestCheckStatus {
            name: "build".to_string(),
            status: Some("COMPLETED".to_string()),
            conclusion: Some("SUCCESS".to_string()),
            url: Some("https://github.com/owner/repo/actions/runs/1".to_string()),
        }],
        issue_comments: vec![PullRequestIssueComment {
            author: Some("dave".to_string()),
            body: "Looks good".to_string(),
            url: Some("https://github.com/owner/repo/pull/42#issuecomment-1".to_string()),
            created_at: None,
        }],
    }
}

fn build_pr_app() -> App {
    let pr = PullRequestDiffSource {
        key: PrSessionKey::new(
            ForgeRepository::github("github.com", "owner", "repo"),
            42,
            "abc1234567890",
        ),
        base_sha: "def0987654321".to_string(),
        title: "Add panel".to_string(),
        url: "https://github.com/owner/repo/pull/42".to_string(),
        head_ref_name: "feature".to_string(),
        base_ref_name: "main".to_string(),
        state: "OPEN".to_string(),
        closed: false,
        merged: false,
    };
    let vcs_info = VcsInfo {
        root_path: PathBuf::from("forge:github.com/owner/repo"),
        head_commit: pr.key.head_sha.clone(),
        branch_name: Some(pr.head_ref_name.clone()),
        vcs_type: VcsType::File,
    };
    let mut session = ReviewSession::new(
        vcs_info.root_path.clone(),
        pr.key.head_sha.clone(),
        Some(pr.head_ref_name.clone()),
        SessionDiffSource::PullRequest,
    );
    session.pr_session_key = Some(pr.key.clone());
    let mut app = App::build(
        Box::new(PrNoopVcs::new(vcs_info.clone())),
        vcs_info,
        Theme::dark(),
        None,
        false,
        vec![DiffFile {
            old_path: None,
            new_path: Some("src/lib.rs".into()),
            status: FileStatus::Modified,
            hunks: vec![],
            is_binary: false,
            is_too_large: false,
            is_unavailable: false,
            is_commit_message: false,
            content_hash: 0,
        }],
        session,
        DiffSource::PullRequest(Box::new(pr)),
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build pr app");
    app.pr_info = Some(sample_pr_info());
    app.rebuild_annotations();
    app
}

#[test]
fn should_take_the_pr_url_from_the_open_pr() {
    let mut app = build_pr_app();
    assert_eq!(
        app.pr_url_in_view(),
        Some("https://github.com/owner/repo/pull/42")
    );
    // The selector's Local tab still means the open PR.
    app.input_mode = InputMode::CommitSelect;
    app.target_tab = TargetTab::Local;
    assert_eq!(
        app.pr_url_in_view(),
        Some("https://github.com/owner/repo/pull/42")
    );
}

#[test]
fn should_not_add_pr_info_to_file_tree() {
    let app = build_pr_app();
    assert!(
        app.line_annotations
            .iter()
            .any(|line| matches!(line, crate::app::AnnotatedLine::PrInfoLine { .. }))
    );
    let items = app.build_visible_items();
    assert_eq!(
        items.len(),
        2,
        "tree should only contain src/ and src/lib.rs"
    );
    assert!(matches!(
        &items[0],
        crate::app::FileTreeItem::Directory { path, .. } if path == "src"
    ));
    assert!(matches!(
        &items[1],
        crate::app::FileTreeItem::File { file_idx: 0, .. }
    ));
    assert_eq!(app.diff_files.len(), 1);
    assert_eq!(
        app.diff_files[0].display_path(),
        std::path::Path::new("src/lib.rs")
    );
}

#[test]
fn should_order_overview_sections_before_file_diffs() {
    let mut app = build_pr_app();
    // The review-comments header only renders once the section has content.
    app.session.review_comments.push(crate::model::Comment::new(
        "review-level".to_string(),
        crate::model::CommentType::from_id("note"),
        None,
    ));
    app.rebuild_annotations();
    assert!(matches!(
        app.line_annotations.first(),
        Some(crate::app::AnnotatedLine::PrInfoLine { line_idx: 0 })
    ));

    let review_header_idx = app
        .line_annotations
        .iter()
        .position(|line| matches!(line, crate::app::AnnotatedLine::ReviewCommentsHeader));
    let issue_header_idx = app
        .line_annotations
        .iter()
        .position(|line| matches!(line, crate::app::AnnotatedLine::IssueCommentsHeader));
    let first_file_idx = app
        .line_annotations
        .iter()
        .position(|line| matches!(line, crate::app::AnnotatedLine::FileHeader { .. }));

    assert!(review_header_idx.is_some());
    assert!(issue_header_idx.is_some());
    assert!(first_file_idx.is_some());
    assert!(review_header_idx.unwrap() < issue_header_idx.unwrap());
    assert!(issue_header_idx.unwrap() < first_file_idx.unwrap());
}

#[test]
fn should_start_overview_at_top_of_main_view() {
    let mut app = build_pr_app();
    app.jump_to_file(0);
    assert!(app.diff_state.cursor_line > 0);

    app.diff_state.cursor_line = 0;
    app.ensure_cursor_visible();
    assert!(crate::ui::pr_info_panel::is_cursor_in_pr_info(&app));
}

#[test]
fn should_keep_overview_at_top_when_hiding_reviewed_files_at_startup() {
    // `show_reviewed = false` used to jump past the PR description to the
    // first file, at a row offset measured before the first frame knew the
    // real width, so a PR review opened scrolled to the bottom.
    for stale_width in [0, 8, 120] {
        let mut app = build_pr_app();
        app.diff_state.viewport_width = stale_width;
        app.rebuild_annotations();

        app.init_show_reviewed(false);

        assert_eq!(app.diff_state.cursor_line, 0, "stale width {stale_width}");
        assert_eq!(app.diff_state.scroll_offset, 0, "stale width {stale_width}");
        assert!(crate::ui::pr_info_panel::is_cursor_in_pr_info(&app));
    }
}

#[test]
fn should_select_first_visible_file_when_hiding_reviewed_files_at_startup() {
    let mut app = build_pr_app();
    app.diff_files.push(DiffFile {
        old_path: None,
        new_path: Some("src/main.rs".into()),
        status: FileStatus::Modified,
        hunks: vec![],
        is_binary: false,
        is_too_large: false,
        is_unavailable: false,
        is_commit_message: false,
        content_hash: 0,
    });
    let files = app.diff_files.clone();
    App::register_diff_files(&mut app.session, &files, false);
    app.session
        .files
        .get_mut(&PathBuf::from("src/lib.rs"))
        .expect("registered file")
        .mark_reviewed();
    app.rebuild_annotations();

    app.init_show_reviewed(false);

    assert_eq!(app.diff_state.cursor_line, 0);
    assert_eq!(app.diff_state.current_file_idx, 1);
}

#[test]
fn should_walk_from_overview_to_first_file_with_next_file() {
    let mut app = build_pr_app();
    app.diff_state.cursor_line = 0;
    app.next_file();
    assert_eq!(app.diff_state.current_file_idx, 0);
    assert!(!crate::ui::pr_info_panel::is_cursor_in_pr_info(&app));
}

#[test]
fn should_build_pr_info_panel_lines() {
    let lines =
        crate::ui::pr_info_panel::build_pr_info_lines(&sample_pr_info(), 80, &Theme::dark());
    let rendered: String = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("Add panel"), "missing title:\n{rendered}");
    assert!(rendered.contains("alice"), "missing author:\n{rendered}");
    assert!(
        rendered.contains("feature") && rendered.contains("main"),
        "missing branch refs:\n{rendered}"
    );
    assert!(rendered.contains("OPEN"), "missing state:\n{rendered}");
    assert!(rendered.contains("Ship it"), "missing body:\n{rendered}");
}

#[test]
fn should_keep_pr_info_annotations_in_sync_with_rendered_lines_at_wrap_boundary() {
    // A description line exactly `width` columns wide fits on one line at
    // `width` but wraps at `width - 1`. The counter (line_annotations) and
    // the renderer must agree on the wrap width, or every row below the
    // panel maps to the wrong annotation. Regression guard for the desync.
    let width = 60usize;
    let mut info = sample_pr_info();
    info.details.body = format!("{} {}", "X".repeat(30), "Y".repeat(29)); // 30 + 1 + 29 = 60

    let mut app = build_pr_app();
    app.pr_info = Some(info);
    app.diff_state.viewport_width = width;
    app.rebuild_annotations();

    let annotated = app
        .line_annotations
        .iter()
        .filter(|line| matches!(line, crate::app::AnnotatedLine::PrInfoLine { .. }))
        .count();

    let mut lines = Vec::new();
    let mut line_idx = 0usize;
    crate::ui::pr_info_panel::append_pr_info_section(&app, &mut lines, &mut line_idx, usize::MAX);

    assert!(annotated > 0, "expected PR-info annotations");
    assert_eq!(
        annotated,
        lines.len(),
        "PrInfoLine annotation count must equal the rendered PR-info line count"
    );
}

#[test]
fn minimal_ui_lands_on_the_first_file_after_the_first_render_of_a_pr_with_a_description() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut app = build_pr_app();
    let info = app.pr_info.as_mut().expect("pr info");
    info.details.body = (1..=12)
        .map(|n| format!("Paragraph {n} of the description, long enough to wrap."))
        .collect::<Vec<_>>()
        .join("\n\n");
    app.rebuild_annotations();

    // `tuicr pr <n>` and the PR selector both reach this before any render,
    // with the viewport unmeasured (the selector path resets `DiffState`).
    assert_eq!(app.diff_state.viewport_width, 0);
    app.minimal_ui = true;
    app.apply_minimal_ui_start();

    // Positioning now would wrap the description at one column and push the
    // cursor past the end of the document, so the landing waits.
    assert!(app.pending_minimal_ui_start);
    assert!(app.diff_state.cursor_line <= app.max_cursor_line());

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    terminal
        .draw(|frame| crate::ui::render(frame, &mut app))
        .expect("draw frame");
    assert!(app.diff_state.viewport_width > 0);
    assert!(app.apply_pending_minimal_ui_start());
    assert!(!app.pending_minimal_ui_start);
    assert!(!app.apply_pending_minimal_ui_start());

    assert!(app.diff_state.cursor_line <= app.max_cursor_line());
    assert_eq!(
        app.diff_state.cursor_line,
        app.review_comments_render_height()
    );
    assert_eq!(app.diff_state.scroll_offset, app.diff_state.cursor_line);
    assert!(matches!(
        app.line_annotations.get(app.diff_state.cursor_line),
        Some(crate::app::AnnotatedLine::FileHeader { file_idx: 0 })
    ));

    let buffer = terminal
        .draw(|frame| crate::ui::render(frame, &mut app))
        .expect("draw frame")
        .buffer
        .clone();
    let text: String = (0..buffer.area.height)
        .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
        .map(|(x, y)| buffer[(x, y)].symbol().to_string())
        .collect();
    assert!(text.contains("src/lib.rs"), "{text}");
}

fn pr_info_annotation_count(app: &App) -> usize {
    app.line_annotations
        .iter()
        .filter(|line| matches!(line, crate::app::AnnotatedLine::PrInfoLine { .. }))
        .count()
}

#[test]
fn should_collapse_pr_description_to_one_row_when_marked_reviewed() {
    let mut app = build_pr_app();
    let expanded_rows = pr_info_annotation_count(&app);
    assert!(expanded_rows > 1);
    let file_header_line = app.calculate_file_scroll_offset(0);
    app.diff_state.cursor_line = 2;

    app.toggle_reviewed();

    assert!(app.session.pr_description_reviewed);
    assert!(!app.dirty);
    assert_eq!(pr_info_annotation_count(&app), 1);
    assert_eq!(app.diff_state.cursor_line, 0);
    assert_eq!(
        app.calculate_file_scroll_offset(0),
        file_header_line + 1 - expanded_rows,
        "rows below the panel shift up by the collapsed rows"
    );
    // The file under the panel is untouched.
    assert!(!app.session.is_file_reviewed(&PathBuf::from("src/lib.rs")));

    let mut lines = Vec::new();
    let mut line_idx = 0usize;
    crate::ui::pr_info_panel::append_pr_info_section(&app, &mut lines, &mut line_idx, usize::MAX);
    assert_eq!(lines.len(), 1);
    let text: String = lines[0]
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(text.contains("✓ PR #42 Add panel"), "collapsed row: {text}");
}

#[test]
fn should_expand_reviewed_pr_description_when_toggled_again() {
    let mut app = build_pr_app();
    let expanded_rows = pr_info_annotation_count(&app);
    app.diff_state.cursor_line = 0;

    app.toggle_reviewed();
    app.toggle_reviewed();

    assert!(!app.session.pr_description_reviewed);
    assert_eq!(pr_info_annotation_count(&app), expanded_rows);
    assert_eq!(app.diff_state.cursor_line, 0);
}

#[test]
fn should_toggle_file_not_description_when_cursor_is_on_a_file() {
    let mut app = build_pr_app();
    app.jump_to_file(0);

    app.toggle_reviewed();

    assert!(!app.session.pr_description_reviewed);
    assert!(app.session.is_file_reviewed(&PathBuf::from("src/lib.rs")));
}

#[test]
fn should_carry_pr_description_reviewed_to_new_head_session() {
    let mut previous = build_pr_app().session.clone();
    previous.pr_description_reviewed = true;
    let next = ReviewSession::new(
        previous.repo_path.clone(),
        "fedcba9876543210".to_string(),
        previous.branch_name.clone(),
        SessionDiffSource::PullRequest,
    );

    let carried = App::reviewed_state_carried_forward(&previous, next, &[], &[]);

    assert!(carried.pr_description_reviewed);
}

#[test]
fn should_unreview_pr_description_on_clear_without_counting_it_as_a_file() {
    let mut app = build_pr_app();
    app.diff_state.cursor_line = 0;
    app.toggle_reviewed();
    assert!(app.session.pr_description_reviewed);

    app.clear_comments(crate::model::ClearScope::CommentsAndReviewed);

    assert!(!app.session.pr_description_reviewed);
    assert!(
        pr_info_annotation_count(&app) > 1,
        "description expands again"
    );
    let message = app.message.as_ref().map(|m| m.content.clone());
    assert_eq!(message.as_deref(), Some("Unreviewed the PR description"));
}

fn draw_full(app: &mut App) -> String {
    let backend = ratatui::backend::TestBackend::new(120, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| crate::ui::app_layout::render(frame, app))
        .expect("draw frame");
    let buffer = terminal.backend().buffer().clone();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn should_lay_out_pr_description_at_real_width_on_first_frame() {
    let body = "Ship it with a reasonably long description line";
    for (mode, stale_width) in [
        (crate::app::DiffViewMode::Unified, 0),
        (crate::app::DiffViewMode::Unified, 8),
        (crate::app::DiffViewMode::SideBySide, 0),
        (crate::app::DiffViewMode::SideBySide, 8),
    ] {
        let mut app = build_pr_app();
        let mut info = sample_pr_info();
        info.details.body = body.to_string();
        app.pr_info = Some(info);
        app.diff_view_mode = mode;
        app.diff_state.wrap_lines = true;
        // What the first frame (0) or a pre-resize frame (8) leaves behind.
        app.diff_state.viewport_width = stale_width;
        app.rebuild_annotations();

        let screen = draw_full(&mut app);

        assert!(
            screen.contains(body),
            "{mode:?} stale width {stale_width}: description must not be wrapped at the stale width\n{screen}"
        );
    }
}

#[test]
fn should_reuse_pr_info_rows_until_width_metadata_or_theme_changes() {
    use crate::ui::pr_info_panel::pr_info_display_lines;
    use std::sync::Arc;

    let mut app = build_pr_app();
    app.diff_state.viewport_width = 80;
    let first = pr_info_display_lines(&app);
    assert!(
        Arc::ptr_eq(&first, &pr_info_display_lines(&app)),
        "same width and metadata reuse the built rows"
    );

    app.diff_state.viewport_width = 60;
    let narrower = pr_info_display_lines(&app);
    assert!(!Arc::ptr_eq(&first, &narrower), "width change rebuilds");

    app.pr_info.as_mut().unwrap().details.body = "Changed body".to_string();
    let edited = pr_info_display_lines(&app);
    assert!(!Arc::ptr_eq(&narrower, &edited), "metadata change rebuilds");
    assert!(edited.iter().any(|line| {
        line.spans
            .iter()
            .any(|s| s.content.contains("Changed body"))
    }));

    app.set_theme(Theme::light());
    assert!(
        !Arc::ptr_eq(&edited, &pr_info_display_lines(&app)),
        "theme change rebuilds"
    );

    app.session.pr_description_reviewed = true;
    assert_eq!(pr_info_display_lines(&app).len(), 1, "reviewed collapses");
    app.session.pr_description_reviewed = false;
    assert!(pr_info_display_lines(&app).len() > 1, "expands again");
}

fn frame_text(buffer: &ratatui::buffer::Buffer) -> String {
    (0..buffer.area.height)
        .flat_map(|y| (0..buffer.area.width).map(move |x| (x, y)))
        .map(|(x, y)| buffer[(x, y)].symbol().to_string())
        .collect()
}

#[test]
fn single_file_view_config_waits_for_measured_width_before_snapping_to_first_file() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut app = build_pr_app();
    app.pr_info.as_mut().expect("pr info").details.body = "description ".repeat(200);
    app.diff_state.viewport_width = 0;
    app.rebuild_annotations();

    // Matches startup config: `single_file_view = true` is applied by
    // `App::toggle_single_file_view()` before the first render has measured
    // the viewport width. Wrapped PR-info height at width 0 is far larger
    // than at the real width, so snapping early scrolls past the first file.
    app.toggle_single_file_view();
    assert!(app.pending_single_file_view_start);
    assert_eq!(app.diff_state.cursor_line, 0);

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    let buffer = terminal
        .draw(|frame| crate::ui::render(frame, &mut app))
        .expect("draw frame")
        .buffer
        .clone();

    // The first frame measures the width, lands the snap, and already titles
    // itself with the file instead of the PR Description the cursor 0 sat on.
    assert!(!app.pending_single_file_view_start);
    let expected = app.calculate_file_scroll_offset(0);
    assert!(
        expected > 0,
        "the wrapped description occupies rows above the file"
    );
    assert_eq!(app.diff_state.cursor_line, expected);
    assert_eq!(app.diff_state.scroll_offset, expected);
    assert!(matches!(
        app.line_annotations.get(expected),
        Some(crate::app::AnnotatedLine::BinaryOrEmpty { file_idx: 0 })
    ));
    let text = frame_text(&buffer);
    assert!(text.contains("src/lib.rs"), "{text}");
    assert!(
        !text.contains("PR Description"),
        "stale first-frame title:\n{text}"
    );
}

#[test]
fn single_file_view_config_sole_pane_header_names_first_file_on_first_frame() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut app = build_pr_app();
    app.pr_info.as_mut().expect("pr info").details.body = "description ".repeat(200);
    app.show_file_list = false;
    app.diff_state.viewport_width = 0;
    app.rebuild_annotations();
    app.toggle_single_file_view();
    assert!(app.is_diff_sole_pane(), "the diff is the sole pane");

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    let buffer = terminal
        .draw(|frame| crate::ui::render(frame, &mut app))
        .expect("draw frame")
        .buffer
        .clone();

    let header: String = (0..buffer.area.width)
        .map(|x| buffer[(x, 0)].symbol().to_string())
        .collect();
    assert!(
        header.contains("src/lib.rs"),
        "first-frame header is not the first file:\n{header}"
    );
    assert!(
        !header.contains("Overview"),
        "first-frame header still shows the overview:\n{header}"
    );
}

#[test]
fn navigation_indexes_follow_pr_overview_and_issue_comments() {
    use super::navigation_index_tests::assert_navigation_matches_linear_scan;
    use super::render_perf_tests::file;

    let mut app = build_pr_app();
    app.diff_files = vec![file("src/a.rs", 4), file("src/b.rs", 5)];
    App::register_diff_files(&mut app.session, &app.diff_files, false);
    app.rebuild_annotations();
    app.sync_viewport_width(35);
    assert_navigation_matches_linear_scan(&mut app);
    app.session.pr_description_reviewed = true;
    app.rebuild_annotations();
    assert_navigation_matches_linear_scan(&mut app);
    app.jump_to_file(1);
    app.toggle_single_file_view();
    assert_navigation_matches_linear_scan(&mut app);
}

#[test]
fn navigation_drops_old_thread_rows_while_refetching_pr_threads() {
    use super::render_perf_tests::file;

    let mut app = build_pr_app();
    app.diff_files = vec![file("src/a.rs", 4), file("src/b.rs", 5)];
    app.rebuild_annotations();
    let offset_without_thread = app.calculate_file_scroll_offset(1);

    app.forge_review_threads.push(RemoteReviewThread {
        id: "thread".into(),
        path: "src/a.rs".into(),
        line: Some(1),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![RemoteReviewComment {
            body: "Old comment".into(),
            ..Default::default()
        }],
    });
    app.rebuild_annotations();
    assert!(app.calculate_file_scroll_offset(1) > offset_without_thread);

    let mut details = sample_pr_info().details;
    // Neither the CLI nor the HTTP transport accepts a URL with a NUL byte.
    details.repository = ForgeRepository::azure("127.0.0.1:\0", "org/project", "repo");
    app.spawn_pr_threads_fetch(&details, None);

    assert_eq!(
        app.calculate_file_scroll_offset(1),
        offset_without_thread,
        "cleared threads should stop shifting file offsets while the replacement fetch is pending"
    );
}
