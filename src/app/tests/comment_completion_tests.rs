//! The comment box's emoji completion popup, driven through [`handle_key`].

use super::render_perf_tests::{app_with, file};
use crate::app::*;
use crate::handler::handle_key;
use crate::model::LineSide;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn comment(vim: bool) -> App {
    let mut app = app_with(vec![file("a.rs", 6)]);
    app.comment_vim_enabled = vim;
    app.focused_panel = FocusedPanel::Diff;
    app.go_to_source_line(3, LineSide::New);
    app.enter_comment_mode(false, Some((3, LineSide::New)));
    app
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        handle_key(app, key(KeyCode::Char(c)));
    }
}

fn selected(app: &App) -> &str {
    let completion = app.comment_completion.as_ref().expect("popup open");
    &completion.items[completion.selected].insert
}

#[test]
fn should_open_after_two_shortcode_characters_and_filter_while_typing() {
    let mut app = comment(false);

    typed(&mut app, "ok :t");
    assert!(app.comment_completion.is_none());

    typed(&mut app, "humbs");
    let items = &app.comment_completion.as_ref().unwrap().items;
    assert_eq!(items[0].insert, ":thumbsup:");
    assert_eq!(items[0].glyph, Some("👍"));
}

#[test]
fn should_move_with_arrows_and_ctrl_n_p_and_wrap() {
    let mut app = comment(false);
    typed(&mut app, ":thumbs");

    handle_key(&mut app, key(KeyCode::Down));
    assert_eq!(selected(&app), ":thumbsdown:");
    handle_key(&mut app, ctrl('n'));
    assert_eq!(selected(&app), ":thumbsup:");
    handle_key(&mut app, ctrl('p'));
    assert_eq!(selected(&app), ":thumbsdown:");
    handle_key(&mut app, key(KeyCode::Up));
    assert_eq!(selected(&app), ":thumbsup:");
    assert_eq!(
        app.comment_buffer, ":thumbs",
        "moving never edits the buffer"
    );
}

#[test]
fn should_accept_on_tab_and_enter_without_saving_or_cycling_the_type() {
    for accept in [KeyCode::Tab, KeyCode::Enter] {
        let mut app = comment(false);
        typed(&mut app, "ship :tad");

        handle_key(&mut app, key(accept));

        assert_eq!(app.input_mode, InputMode::Comment, "{accept:?}");
        assert_eq!(app.comment_buffer, "ship :tada:", "{accept:?}");
        assert_eq!(app.comment_cursor, app.comment_buffer.len(), "{accept:?}");
        assert!(app.comment_completion.is_none(), "{accept:?}");
    }
}

#[test]
fn should_close_only_the_popup_on_esc_until_the_fragment_ends() {
    let mut app = comment(false);
    typed(&mut app, ":tad");

    handle_key(&mut app, key(KeyCode::Esc));
    assert_eq!(app.input_mode, InputMode::Comment);
    assert!(app.comment_completion.is_none());

    typed(&mut app, "a");
    assert!(
        app.comment_completion.is_none(),
        "stays closed in this fragment"
    );

    typed(&mut app, ": :ro");
    assert!(
        app.comment_completion.is_some(),
        "a new fragment reopens it"
    );
}

#[test]
fn should_close_when_a_non_shortcode_character_is_typed() {
    let mut app = comment(false);
    typed(&mut app, ":tad");

    typed(&mut app, " ");

    assert!(app.comment_completion.is_none());
}

#[test]
fn should_complete_in_vim_insert_mode_and_keep_insert_on_esc() {
    let mut app = comment(true);
    typed(&mut app, "nice :tad");
    assert!(app.comment_completion.is_some());

    handle_key(&mut app, key(KeyCode::Esc));
    assert!(app.comment_completion.is_none());
    assert!(
        !app.comment_vim_in_normal_mode(),
        "Esc closed the popup, not Insert"
    );

    typed(&mut app, "a: :thumbsu");
    handle_key(&mut app, key(KeyCode::Enter));

    assert_eq!(app.comment_buffer, "nice :tada: :thumbsup:");
    assert!(!app.comment_vim_in_normal_mode());
    typed(&mut app, "!");
    assert_eq!(
        app.comment_buffer, "nice :tada: :thumbsup:!",
        "editor cursor follows"
    );
}

#[test]
fn should_not_open_in_vim_normal_mode() {
    let mut app = comment(true);
    typed(&mut app, "x :ta");
    handle_key(&mut app, key(KeyCode::Esc));
    handle_key(&mut app, key(KeyCode::Esc));
    assert!(app.comment_completion.is_none());
    assert!(app.comment_vim_in_normal_mode());
}

#[test]
fn should_clear_the_popup_when_the_comment_closes() {
    let mut app = comment(false);
    typed(&mut app, ":tad");

    handle_key(&mut app, ctrl('c'));

    assert_eq!(app.input_mode, InputMode::Normal);
    assert!(app.comment_completion.is_none());
}

// -- `@` mentions --

use crate::forge::remote_comments::{RemoteCommentSide, RemoteReviewComment, RemoteReviewThread};
use crate::forge::traits::{
    ForgeRepository, MentionUser, PullRequestDetails, PullRequestInfo, PullRequestIssueComment,
    PullRequestReviewStatus,
};

fn repo() -> ForgeRepository {
    ForgeRepository::github("github.com", "octo", "demo")
}

/// A comment box in a GitHub PR by `alice`, with `bob` and the `security`
/// team requested, `carol`'s review, `dave`'s PR comment and
/// `erin`'s review thread. Background fetches are parked for the guard's life.
fn pr_comment(vim: bool) -> (App, super::super::pr::SuppressPrBackgroundSpawns) {
    let guard = super::super::pr::SuppressPrBackgroundSpawns::new();
    let mut app = comment(vim);
    let details = PullRequestDetails {
        repository: repo(),
        number: 1,
        title: "t".into(),
        url: String::new(),
        state: "OPEN".into(),
        is_draft: false,
        author: Some("alice".into()),
        head_ref_name: "feat".into(),
        base_ref_name: "main".into(),
        head_sha: "2222".into(),
        base_sha: "1111".into(),
        body: String::new(),
        updated_at: None,
        closed: false,
        merged_at: None,
        diff_start_sha: None,
    };
    app.diff_source =
        DiffSource::PullRequest(Box::new(PullRequestDiffSource::from_details(&details)));
    let mut info = PullRequestInfo::from_details(details);
    info.requested_reviewers = vec!["bob".into(), "security".into()];
    info.requested_teams = vec!["security".into()];
    info.latest_reviews = vec![PullRequestReviewStatus {
        author: Some("carol".into()),
        state: "APPROVED".into(),
        submitted_at: None,
    }];
    info.issue_comments = vec![PullRequestIssueComment {
        author: Some("dave".into()),
        body: String::new(),
        url: None,
        created_at: None,
    }];
    app.pr_info = Some(info);
    app.forge_review_threads = vec![RemoteReviewThread {
        id: "t".into(),
        path: "a.rs".into(),
        line: Some(1),
        side: RemoteCommentSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: ["erin", "alice"]
            .map(|author| RemoteReviewComment {
                author: Some(author.into()),
                ..Default::default()
            })
            .to_vec(),
    }];
    (app, guard)
}

fn inserts(app: &App) -> Vec<&str> {
    app.comment_completion.as_ref().map_or(Vec::new(), |c| {
        c.items.iter().map(|i| i.insert.as_str()).collect()
    })
}

fn user(login: &str, name: Option<&str>) -> MentionUser {
    MentionUser {
        login: login.into(),
        name: name.map(str::to_string),
    }
}

fn deliver_users(
    app: &mut App,
    repository: ForgeRepository,
    result: std::result::Result<Vec<MentionUser>, String>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    app.mention_users_rx = Some(rx);
    tx.send(MentionUsersEvent { repository, result }).unwrap();
    app.poll_mention_users_events();
}

#[test]
fn should_list_pr_participants_on_a_bare_at_sign() {
    let (mut app, _guard) = pr_comment(false);

    typed(&mut app, "thanks @");

    assert_eq!(
        inserts(&app),
        ["@alice ", "@bob ", "@carol ", "@dave ", "@erin "],
        "each participant once, the team name left out"
    );
    assert_eq!(
        app.mention_users_repository,
        Some(repo()),
        "the first `@` starts the users fetch"
    );
}

#[test]
fn should_add_repository_users_with_names_when_they_arrive_and_keep_the_selection() {
    let (mut app, _guard) = pr_comment(false);
    typed(&mut app, "@");
    handle_key(&mut app, key(KeyCode::Down));

    deliver_users(
        &mut app,
        repo(),
        Ok(vec![
            user("alice", Some("Alice Liddell")),
            user("zed", Some("Zed Bob")),
        ]),
    );

    let completion = app.comment_completion.as_ref().unwrap();
    assert_eq!(completion.items.last().unwrap().insert, "@zed ");
    assert_eq!(completion.items[0].detail.as_deref(), Some("Alice Liddell"));
    assert_eq!(selected(&app), "@bob ", "the selection stays on bob");
    assert!(app.mention_users_rx.is_none());
}

#[test]
fn should_rank_login_prefix_before_name_or_substring_matches_and_participants_first() {
    let (mut app, _guard) = pr_comment(false);
    app.mention_users_repository = Some(repo());
    app.mention_users = vec![
        user("bobby", None),
        user("zed", Some("Zed Bob")),
        user("jimbob", None),
    ];

    typed(&mut app, "@Bo");

    assert_eq!(inserts(&app), ["@bob ", "@bobby ", "@zed ", "@jimbob "]);
}

#[test]
fn should_insert_the_login_and_a_space_on_accept() {
    for vim in [false, true] {
        let (mut app, _guard) = pr_comment(vim);
        typed(&mut app, "cc @ca");

        handle_key(&mut app, key(KeyCode::Tab));
        typed(&mut app, "ok");

        assert_eq!(app.comment_buffer, "cc @carol ok", "vim: {vim}");
        assert!(app.comment_completion.is_none(), "vim: {vim}");
    }
}

#[test]
fn should_fetch_repository_users_once_per_repository() {
    let (mut app, _guard) = pr_comment(false);
    typed(&mut app, "@");
    deliver_users(&mut app, repo(), Ok(vec![user("zed", None)]));

    typed(&mut app, " @z");

    assert_eq!(inserts(&app), ["@zed "], "the cached users are reused");
    assert!(app.mention_users_rx.is_none(), "no second fetch");
}

#[test]
fn should_drop_users_for_another_repository_and_warn_on_failure() {
    let (mut app, _guard) = pr_comment(false);
    typed(&mut app, "@");

    let other = ForgeRepository::github("github.com", "octo", "other");
    deliver_users(&mut app, other, Ok(vec![user("zed", None)]));
    assert!(app.mention_users.is_empty());

    deliver_users(&mut app, repo(), Err("HTTP 502".into()));
    let message = app.message.as_ref().expect("a warning");
    assert_eq!(message.message_type, MessageType::Warning);
    assert!(message.content.contains("HTTP 502"), "{}", message.content);
    assert_eq!(inserts(&app).len(), 5, "participants still complete");
}

#[test]
fn should_not_complete_mentions_outside_pr_mode() {
    let mut app = comment(false);

    typed(&mut app, "@a");

    assert!(app.comment_completion.is_none());
    assert!(app.mention_users_repository.is_none(), "nothing fetched");
}
