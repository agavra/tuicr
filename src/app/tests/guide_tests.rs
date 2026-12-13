use crate::app::guide::GuideGroup;
use crate::app::*;
use crate::model::{DiffFile, DiffHunk, DiffLine, FileStatus, LineOrigin, ReviewGuide};
use crate::vcs::traits::{VcsBackend, VcsInfo, VcsType};

struct StubVcs(VcsInfo);

impl VcsBackend for StubVcs {
    fn info(&self) -> &VcsInfo {
        &self.0
    }

    fn get_working_tree_diff(
        &self,
        _highlighter: &crate::syntax::SyntaxHighlighter,
    ) -> crate::error::Result<Vec<DiffFile>> {
        Ok(Vec::new())
    }

    fn fetch_context_lines(
        &self,
        _file_path: &std::path::Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
        _start_line: u32,
        _end_line: u32,
    ) -> crate::error::Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }

    fn file_line_count(
        &self,
        _path: &std::path::Path,
        _status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> crate::error::Result<u32> {
        Ok(100)
    }
}

fn line(n: u32) -> DiffLine {
    DiffLine {
        origin: LineOrigin::Addition,
        content: format!("line {n}"),
        raw_content: None,
        old_lineno: None,
        new_lineno: Some(n),
        highlighted_spans: None,
        stage: None,
    }
}

fn make_file(path: &str, lines: u32) -> DiffFile {
    DiffFile {
        old_path: None,
        new_path: Some(PathBuf::from(path)),
        status: FileStatus::Modified,
        hunks: vec![DiffHunk {
            header: format!("@@ -0,0 +1,{lines} @@"),
            lines: (1..=lines).map(line).collect(),
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: lines,
        }],
        is_binary: false,
        is_too_large: false,
        is_commit_message: false,
        content_hash: u64::from(lines),
    }
}

fn app_with(files: &[(&str, u32)]) -> App {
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
    let mut app = App::build(
        Box::new(StubVcs(vcs_info.clone())),
        vcs_info,
        crate::theme::Theme::dark(),
        None,
        false,
        files.iter().map(|(p, n)| make_file(p, *n)).collect(),
        session,
        DiffSource::WorkingTree,
        InputMode::Normal,
        Vec::new(),
        None,
        None,
    )
    .expect("build app");
    app.diff_state.viewport_height = 20;
    app
}

const GUIDE: &str = r#"{
    "title": "Login",
    "intent": "Users can log in.",
    "sections": [
        {"title": "Model", "overview": "The user type.", "diffs": [
            {"file": "src/model/user.rs", "summary": "User type"},
            {"file": "src/model/auth.rs", "summary": "Auth"}
        ]},
        {"title": "Wiring", "overview": "", "diffs": [
            {"file": "src/api/login.rs", "summary": "Endpoint"}
        ]}
    ]
}"#;

const FILES: &[(&str, u32)] = &[
    ("README.md", 4),
    ("src/api/login.rs", 7),
    ("src/model/auth.rs", 5),
    ("src/model/user.rs", 6),
];

fn guided_app() -> App {
    let mut app = app_with(FILES);
    app.session.guide = Some(ReviewGuide::parse(GUIDE).unwrap());
    app.apply_guide_order();
    app
}

fn paths(app: &App) -> Vec<String> {
    app.diff_files
        .iter()
        .map(|f| f.display_path().display().to_string())
        .collect()
}

fn file_idx(app: &App, path: &str) -> usize {
    app.diff_files
        .iter()
        .position(|f| f.display_path().to_str() == Some(path))
        .unwrap()
}

fn assert_cursor_on_header_of(app: &App, path: &str) {
    let expected = file_idx(app, path);
    assert_eq!(app.diff_state.current_file_idx, expected);
    let header = app.calculate_file_scroll_offset(expected);
    assert!(
        matches!(
            app.line_annotations.get(header),
            Some(AnnotatedLine::FileHeader { file_idx }) if *file_idx == expected
        ),
        "header row of {path} is {:?}",
        app.line_annotations.get(header)
    );
    assert!(
        (header..header + 3).contains(&app.diff_state.cursor_line),
        "cursor {} is not at {path}'s header {header}",
        app.diff_state.cursor_line
    );
}

#[test]
fn should_order_files_by_guide_section_with_unplaced_files_last() {
    let app = guided_app();
    assert_eq!(
        paths(&app),
        vec![
            "src/model/user.rs",
            "src/model/auth.rs",
            "src/api/login.rs",
            "README.md"
        ]
    );
}

#[test]
fn should_show_a_heading_per_section_in_the_file_tree() {
    let app = guided_app();
    let rows: Vec<String> = app
        .build_visible_items()
        .iter()
        .map(|item| match item {
            FileTreeItem::Section { group } => format!("# {}", app.guide_group_title(*group)),
            FileTreeItem::File { file_idx, .. } => app.diff_files[*file_idx]
                .display_path()
                .display()
                .to_string(),
            FileTreeItem::Directory { path, .. } => format!("{path}/"),
            FileTreeItem::GuideOverview => "Overview".to_string(),
            FileTreeItem::KindHeading { kind, .. } => format!("## {}", kind.label()),
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            "Overview",
            "# Model",
            "src/model/user.rs",
            "src/model/auth.rs",
            "# Wiring",
            "src/api/login.rs",
            "# Not in the guide",
            "## Docs",
            "README.md",
        ]
    );
}

#[test]
fn should_open_the_overview_from_its_row_in_the_file_tree() {
    let mut app = guided_app();
    app.next_guide_section();
    assert!(!app.is_guide_overview_shown());

    assert_eq!(
        app.build_visible_items().first(),
        Some(&FileTreeItem::GuideOverview)
    );
    app.go_to_guide_overview();
    assert!(app.is_guide_overview_shown());
    assert_eq!(app.current_guide_group(), None);
    assert_eq!(app.file_list_state.selected(), 0);
}

#[test]
fn should_go_to_the_overview_on_jump_to_top() {
    let mut app = guided_app();
    app.next_guide_section();
    app.next_guide_section();

    app.jump_to_top();

    assert!(app.is_guide_overview_shown());
    assert_eq!(app.file_list_state.selected(), 0);
}

#[test]
fn should_keep_directory_order_when_the_guide_is_switched_off() {
    let mut app = guided_app();
    app.toggle_guide_view();
    assert_eq!(
        paths(&app),
        vec![
            "README.md",
            "src/api/login.rs",
            "src/model/auth.rs",
            "src/model/user.rs"
        ]
    );
    assert!(
        app.build_visible_items()
            .iter()
            .all(|item| !matches!(item, FileTreeItem::Section { .. }))
    );
}

#[test]
fn should_step_through_sections_in_order() {
    let mut app = guided_app();
    assert_eq!(app.current_guide_group(), None);

    app.next_guide_section();
    assert_eq!(app.current_guide_group(), Some(GuideGroup::Section(0)));
    assert_cursor_on_header_of(&app, "src/model/user.rs");

    app.next_guide_section();
    assert_eq!(app.current_guide_group(), Some(GuideGroup::Section(1)));
    assert_cursor_on_header_of(&app, "src/api/login.rs");

    app.next_guide_section();
    assert_eq!(app.current_guide_group(), Some(GuideGroup::Unplaced));

    app.prev_guide_section();
    assert_eq!(app.current_guide_group(), Some(GuideGroup::Section(1)));
}

#[test]
fn should_mark_every_file_of_the_section_reviewed_and_move_on() {
    let mut app = guided_app();
    app.next_guide_section();
    app.toggle_section_reviewed();

    assert!(
        app.session
            .is_file_reviewed(&PathBuf::from("src/model/user.rs"))
    );
    assert!(
        app.session
            .is_file_reviewed(&PathBuf::from("src/model/auth.rs"))
    );
    assert!(
        !app.session
            .is_file_reviewed(&PathBuf::from("src/api/login.rs"))
    );
    assert_eq!(app.guide_group_progress(GuideGroup::Section(0)), (2, 2));
    assert_eq!(app.current_guide_group(), Some(GuideGroup::Section(1)));
}

#[test]
fn should_unmark_a_section_whose_files_are_all_reviewed() {
    let mut app = guided_app();
    app.next_guide_section();
    app.toggle_group_reviewed(GuideGroup::Section(0));
    app.toggle_group_reviewed(GuideGroup::Section(0));
    assert_eq!(app.guide_group_progress(GuideGroup::Section(0)), (0, 2));
}

#[test]
fn should_keep_the_cursor_on_the_current_file_when_the_guide_is_toggled() {
    let mut app = guided_app();
    app.next_guide_section();
    app.next_guide_section();
    assert_cursor_on_header_of(&app, "src/api/login.rs");

    app.toggle_guide_view();
    assert_cursor_on_header_of(&app, "src/api/login.rs");

    app.toggle_guide_view();
    assert_cursor_on_header_of(&app, "src/api/login.rs");
}

#[test]
fn should_take_a_guide_written_by_another_process() {
    let base = app_with(FILES).session.clone();
    let mut current = base.clone();
    let mut latest = base.clone();
    latest.guide = Some(ReviewGuide::parse(GUIDE).unwrap());

    let changed = App::merge_external_session_changes(&mut current, &base, &latest);
    assert_eq!(changed, 1);
    assert_eq!(current.guide, latest.guide);
}

#[test]
fn should_keep_a_local_guide_change_over_an_external_one() {
    let base = app_with(FILES).session.clone();
    let mut current = base.clone();
    current.guide = Some(ReviewGuide::parse(GUIDE).unwrap());
    let mut latest = base.clone();
    let mut other = ReviewGuide::parse(GUIDE).unwrap();
    other.title = "Other".into();
    latest.guide = Some(other);

    App::merge_external_session_changes(&mut current, &base, &latest);
    assert_eq!(current.guide.unwrap().title, "Login");
}

#[test]
fn should_list_a_sections_tests_and_docs_after_its_code_under_their_own_labels() {
    let mut app = app_with(&[
        ("src/view.rs", 3),
        ("tests/view_test.rs", 3),
        ("docs/view.md", 3),
        ("src/model.rs", 3),
    ]);
    app.session.guide = Some(
        ReviewGuide::parse(
            r#"{"title":"T","intent":"","sections":[{"title":"View","overview":"","diffs":[
                {"file":"tests/view_test.rs","summary":""},
                {"file":"docs/view.md","summary":""},
                {"file":"src/view.rs","summary":""},
                {"file":"src/model.rs","summary":""}]}]}"#,
        )
        .unwrap(),
    );
    app.apply_guide_order();

    let rows: Vec<String> = app
        .build_visible_items()
        .iter()
        .map(|item| match item {
            FileTreeItem::GuideOverview => "Overview".to_string(),
            FileTreeItem::Section { group } => format!("# {}", app.guide_group_title(*group)),
            FileTreeItem::KindHeading { kind, .. } => format!("## {}", kind.label()),
            FileTreeItem::File { file_idx, .. } => app.diff_files[*file_idx]
                .display_path()
                .display()
                .to_string(),
            FileTreeItem::Directory { path, .. } => format!("{path}/"),
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            "Overview",
            "# View",
            "src/view.rs",
            "src/model.rs",
            "## Docs",
            "docs/view.md",
            "## Tests",
            "tests/view_test.rs",
        ]
    );

    app.jump_to_guide_kind(GuideGroup::Section(0), crate::model::FileKind::Test);
    assert_cursor_on_header_of(&app, "tests/view_test.rs");
}

#[test]
fn should_build_a_guide_request_naming_the_files_and_how_to_attach_the_guide() {
    let app = app_with(FILES);
    let request = app.guide_request_text();
    for (path, _) in FILES {
        assert!(request.contains(&format!("- {path}\n")), "{path} missing");
    }
    assert!(request.contains("\"sections\""));
    assert!(request.contains("tuicr review guide set --session"));
}

#[test]
fn should_put_custom_guide_instructions_before_the_fixed_json_shape() {
    let mut app = app_with(FILES);
    app.guide_prompt = Some("Group by feature, tests last.".into());
    let request = app.guide_request_text();
    assert!(request.contains("Group by feature, tests last.\n\nEvery file must appear"));
    assert!(!request.contains("2-8 sections"));
    assert!(request.contains("\"unplacedFiles\""));
}
