//! Modal renderers for `:submit*`: the unmappable-comment resolver and the
//! final confirmation. Driven off `App::submit_state`.

use crate::ui::app_layout::centered_rect;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};

use crate::app::{App, SUBMIT_PICKER_EVENTS};
use crate::forge::submit::{ResolverAction, SubmitEvent, UnmappableItem};
use crate::input::{Action, KeyContext};
use crate::ui::comment_panel::{confirm_controls, render_confirmation};
use crate::ui::status_bar::hint_list;
use crate::ui::styles;
use crate::ui::text_utils::wrap_spans;

/// Render the bare-`:submit` action picker. Lists the available review
/// events plus a Cancel row; the user picks one with j/k + Enter (or
/// Esc to cancel).
pub fn render_submit_action_picker(frame: &mut Frame, app: &App) {
    let theme = &app.theme;
    let area = centered_rect(40, 50, modal_anchor(app, frame.area()));
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(format!(" Submit review to {}? ", app.forge_display_name()))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .style(styles::popup_style(theme))
        .border_style(styles::border_style(theme, true));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(""));
    for (i, (label, _)) in SUBMIT_PICKER_EVENTS.iter().enumerate() {
        let style = if i == app.submit_picker_cursor {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default()
        };
        let cursor = if i == app.submit_picker_cursor {
            ">"
        } else {
            " "
        };
        lines.push(Line::from(Span::styled(format!("{cursor} {label}"), style)));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        hint_list(
            app,
            KeyContext::SubmitPicker,
            &[
                (&[Action::Select], "submit"),
                (&[Action::ExitMode], "cancel"),
            ],
            ": ",
            "   ",
        ),
        Style::default().fg(theme.fg_secondary),
    )));

    let paragraph = Paragraph::new(lines).style(styles::popup_style(theme));
    frame.render_widget(paragraph, inner);
}

/// Render the modal listing comments the mapper could not place inline,
/// with per-row toggle between "Move to summary" / "Omit". Centered overlay
/// with a 70%-wide / 50%-tall area to give the rows breathing room.
pub fn render_submit_resolver(frame: &mut Frame, app: &App) {
    let theme = &app.theme;
    let Some(state) = app.submit_state.as_ref() else {
        return;
    };
    let area = centered_rect(70, 50, modal_anchor(app, frame.area()));

    frame.render_widget(Clear, area);

    let n = state.unmappable.len();
    let title = format!(
        " {n} comment{s} cannot be posted inline ",
        s = if n == 1 { "" } else { "s" }
    );

    let block = Block::default()
        .title(title)
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .style(styles::popup_style(theme))
        .border_style(styles::border_style(theme, true));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Rows scroll in a `List` (selection-aware); the footer is pinned below.
    let [list_area, footer_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
    let width = list_area.width.saturating_sub(1).max(1) as usize;
    let items: Vec<ListItem> = state
        .unmappable
        .iter()
        .zip(state.resolver_choices.iter())
        .enumerate()
        .map(|(i, (item, action))| {
            let cursor = if i == state.resolver_cursor { ">" } else { " " };
            let action_label = match action {
                ResolverAction::MoveToSummary => "[x] Move to summary",
                ResolverAction::Omit => "[ ] Omit             ",
            };
            let text = format!(
                "{cursor} {action_label}  {row}",
                row = describe_row(app, item)
            );
            // Wrap by display width so wide (CJK) text is never clipped.
            let lines: Vec<Line> = wrap_spans(&[Span::raw(text)], width)
                .into_iter()
                .take(list_area.height.max(1) as usize)
                .map(Line::from)
                .collect();
            ListItem::new(lines)
        })
        .collect();
    let list = List::new(items)
        .style(styles::popup_style(theme))
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD));
    let mut list_state = ListState::default();
    list_state.select(Some(state.resolver_cursor.min(n.saturating_sub(1))));
    frame.render_stateful_widget(list, list_area, &mut list_state);

    let footer = Paragraph::new(Line::from(Span::styled(
        hint_list(
            app,
            KeyContext::SubmitResolver,
            &[
                (&[Action::Select], "toggle action"),
                (&[Action::SubmitResolverAdvance], "submit"),
                (&[Action::ExitMode], "cancel"),
            ],
            ": ",
            "   ",
        ),
        Style::default().fg(theme.fg_secondary),
    )))
    .style(styles::popup_style(theme));
    frame.render_widget(footer, footer_area);
}

/// Show the submit details and any warnings before posting.
pub fn render_submit_confirm(frame: &mut Frame, app: &App) {
    let theme = &app.theme;
    let Some(state) = app.submit_state.as_ref() else {
        return;
    };
    let anchor = modal_anchor(app, frame.area());
    let width = anchor
        .centered_horizontally(Constraint::Percentage(60))
        .width;
    let area = anchor.centered_horizontally(Constraint::Length(width.max(54).min(anchor.width)));

    let forge = app.forge_display_name();
    let draft = state.event == SubmitEvent::Draft;
    let pending_draft = draft
        && app
            .forge_kind()
            .is_some_and(|kind| kind.supports_pending_reviews());
    let (title, primary) = match (draft, pending_draft) {
        (true, true) => (format!(" Push pending {forge} review? "), "push draft"),
        (true, false) => (format!(" Publish comments to {forge}? "), "publish"),
        (false, _) => (format!(" Submit review to {forge}? "), "submit"),
    };

    let block = Block::default()
        .title(title)
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .style(styles::popup_style(theme))
        .border_style(styles::border_style(theme, true));

    let moved_count = state
        .resolver_choices
        .iter()
        .filter(|a| **a == ResolverAction::MoveToSummary)
        .count();
    let omit_count = state.resolver_choices.len() - moved_count;
    let body_summary = body_summary_label(app, moved_count);

    // Put notices above the details so short terminals show the warnings first.
    let mut lines = Vec::new();
    if pending_draft {
        lines.extend([
            Line::styled(
                format!("This will create a pending {forge} review."),
                Style::default().fg(theme.fg_secondary),
            ),
            Line::styled(
                format!("It will not publish until you finish it in {forge}."),
                Style::default().fg(theme.fg_secondary),
            ),
        ]);
    } else if draft {
        lines.push(Line::styled(
            "This will publish your comments immediately.",
            Style::default().fg(theme.pending),
        ));
    }

    let stale = app.submit_head_is_stale();
    if stale {
        let style = Style::default().fg(theme.pending);
        let current = app
            .current_pr_head
            .as_deref()
            .map(short_sha)
            .unwrap_or_default();
        lines.extend([
            Line::styled("Warning: this review targets an older PR revision.", style),
            Line::styled(format!("Current PR head: {current}"), style),
            Line::styled(
                format!("Some comments may appear outdated on {forge}."),
                style,
            ),
        ]);
    }
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    if !draft {
        lines.push(Line::from(format!(
            "Event: {label}",
            label = state.event.human_label()
        )));
    }
    lines.push(Line::from(format!("Inline: {n}", n = state.mappable.len())));
    lines.push(Line::from(format!("Moved to summary: {moved_count}")));
    lines.push(Line::from(format!("Omitted: {omit_count}")));
    lines.push(Line::from(format!("Body: {body_summary}")));
    lines.push(Line::from(format!(
        "Head: {sha}",
        sha = short_sha(&state.commit_id)
    )));

    let mut choices = vec![(Action::ConfirmYes, primary), (Action::ConfirmNo, "cancel")];
    if stale {
        choices.push((Action::SubmitReloadPr, "reload"));
    }
    let controls = confirm_controls(app, KeyContext::SubmitConfirm, &choices);
    let body = Paragraph::new(lines).wrap(Wrap { trim: true });
    render_confirmation(frame, area, block, body, controls);
}

/// The type tag here must match what submit actually sends, so it goes
/// through the same `forge.comment_type_format` rendering.
fn describe_row(app: &App, item: &UnmappableItem) -> String {
    let type_tag = crate::forge::submit::SubmitContext::new(&app.forge_config, &app.comment_types)
        .type_tag(&item.comment.comment_type);
    let path = item.file.display();
    let content = item
        .comment
        .content
        .replace("\r\n", " ")
        .replace(['\r', '\n'], " ");
    let preview: String = content.chars().take(40).collect();
    let ellipsis = if content.chars().count() > 40 {
        "…"
    } else {
        ""
    };
    let reason = item.reason.human_label();
    format!("{path} {type_tag}{preview}{ellipsis}  ({reason})")
}

fn body_summary_label(app: &App, moved_count: usize) -> String {
    let review_level = app
        .session
        .review_comments
        .iter()
        .filter(|c| !c.is_locked())
        .count();
    match (review_level, moved_count) {
        (0, 0) => "empty".to_string(),
        (n, 0) => format!("{n} review comment{s}", s = plural(n)),
        (0, m) => format!("{m} unplaced comment{s}", s = plural(m)),
        (n, m) => format!("{n} review comment{sn} + {m} unplaced", sn = plural(n)),
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// The submit modals should center over the diff pane when one is visible
/// (file list off to the side would otherwise tug the visual centre left).
/// Falls back to the full frame when no diff area is laid out yet.
fn modal_anchor(app: &App, fallback: Rect) -> Rect {
    app.diff_area.unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, DiffSource, InputMode, PullRequestDiffSource, SubmitState};
    use crate::error::Result as TuicrResult;
    use crate::error::TuicrError;
    use crate::forge::submit::{GhSide, InlineComment};
    use crate::forge::traits::{ForgeRepository, PrSessionKey};
    use crate::model::ReviewSession;
    use crate::model::comment::{Comment, CommentType};
    use crate::model::diff_types::FileStatus;
    use crate::model::{DiffFile, DiffLine, SessionDiffSource};
    use crate::syntax::SyntaxHighlighter;
    use crate::theme::Theme;
    use crate::vcs::traits::{VcsBackend, VcsChangeStatus, VcsInfo, VcsType};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use std::path::{Path, PathBuf};

    struct SnapshotVcs {
        info: VcsInfo,
    }

    impl VcsBackend for SnapshotVcs {
        fn info(&self) -> &VcsInfo {
            &self.info
        }
        fn get_working_tree_diff(&self, _h: &SyntaxHighlighter) -> TuicrResult<Vec<DiffFile>> {
            Err(TuicrError::NoChanges)
        }
        fn fetch_context_lines(
            &self,
            _p: &Path,
            _s: FileStatus,
            _ref_commit: Option<&str>,
            _start: u32,
            _end: u32,
        ) -> TuicrResult<Vec<DiffLine>> {
            Ok(Vec::new())
        }
        fn get_change_status(&self) -> TuicrResult<VcsChangeStatus> {
            Ok(VcsChangeStatus {
                staged: false,
                unstaged: false,
            })
        }
        fn file_line_count(
            &self,
            _p: &Path,
            _s: FileStatus,
            _ref_commit: Option<&str>,
        ) -> TuicrResult<u32> {
            Ok(0)
        }
    }

    fn make_pr_app() -> App {
        make_pr_app_for(ForgeRepository::github("github.com", "agavra", "tuicr"))
    }

    fn make_pr_app_for(repo: ForgeRepository) -> App {
        let vcs_info = VcsInfo {
            root_path: PathBuf::from("/tmp"),
            head_commit: "abcdef0123".to_string(),
            branch_name: Some("feat".to_string()),
            vcs_type: VcsType::File,
        };
        let session = ReviewSession::new(
            vcs_info.root_path.clone(),
            vcs_info.head_commit.clone(),
            vcs_info.branch_name.clone(),
            SessionDiffSource::PullRequest,
        );
        let pr_source = PullRequestDiffSource {
            key: PrSessionKey::new(repo, 125, "abcdef0123".to_string()),
            base_sha: "0000".to_string(),
            title: "test".to_string(),
            url: "https://example".to_string(),
            head_ref_name: "feat".to_string(),
            base_ref_name: "main".to_string(),
            state: "OPEN".to_string(),
            closed: false,
            merged: false,
        };
        let mut app = App::build(
            Box::new(SnapshotVcs {
                info: vcs_info.clone(),
            }),
            vcs_info,
            Theme::dark(),
            None,
            false,
            Vec::new(),
            session,
            DiffSource::PullRequest(Box::new(pr_source)),
            InputMode::Normal,
            Vec::new(),
            None,
            None,
        )
        .expect("build app");
        app.current_pr_head = Some("abcdef0123".to_string());
        app
    }

    fn inline(line: u32) -> InlineComment {
        InlineComment {
            path: PathBuf::from("src/lib.rs"),
            line,
            side: GhSide::Right,
            counterpart_line: None,
            start_line: None,
            start_side: None,
            range_anchors: None,
            old_path: None,
            body: "x".to_string(),
            comment_id: "test-comment-id".to_string(),
        }
    }

    fn unmappable_item(
        file: &str,
        ty: CommentType,
        body: &str,
        reason: crate::forge::submit::UnmappableReason,
    ) -> UnmappableItem {
        UnmappableItem {
            comment: Comment::new(body.to_string(), ty, None),
            file: PathBuf::from(file),
            reason,
        }
    }

    fn buffer_text(buffer: &Buffer) -> String {
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn draw_resolver(app: &App) -> Buffer {
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_submit_resolver(frame, app))
            .expect("draw");
        terminal.backend().buffer().clone()
    }

    fn draw_confirm(app: &App) -> Buffer {
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_submit_confirm(frame, app))
            .expect("draw");
        terminal.backend().buffer().clone()
    }

    fn draw_picker(app: &App) -> Buffer {
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_submit_action_picker(frame, app))
            .expect("draw");
        terminal.backend().buffer().clone()
    }

    #[test]
    fn picker_renders_events_and_cursor_marker_at_each_row() {
        // (cursor, expected_marker, also_check_full_labels_on_cursor_0)
        let rows: &[(usize, &str, bool)] =
            &[(0, "> Comment", true), (2, "> Request changes", false)];
        for (cursor, expected_marker, check_full) in rows {
            let mut app = make_pr_app();
            app.submit_picker_cursor = *cursor;
            let buffer = draw_picker(&app);
            let text = buffer_text(&buffer);
            assert!(text.contains(expected_marker), "cursor={cursor}");
            if *check_full {
                assert!(text.contains("Submit review to GitHub?"));
                assert!(text.contains("Comment"));
                assert!(text.contains("Approve"));
                assert!(text.contains("Request changes"));
                assert!(text.contains("Draft"));
                assert!(text.contains("Enter: submit"));
                assert!(text.contains("Esc: cancel"));
            } else {
                // Row-2 case: the old Comment marker must no longer be present.
                assert!(!text.contains("> Comment"), "cursor={cursor}");
            }
        }
    }

    #[test]
    fn resolver_scrolls_to_selected_row_and_keeps_footer() {
        use crate::forge::submit::UnmappableReason;
        let mut app = make_pr_app();
        let n = 12;
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: Vec::new(),
            unmappable: (0..n)
                .map(|i| {
                    unmappable_item(
                        &format!("file{i:02}.rs"),
                        CommentType::from_id("note"),
                        "first line\nsecond line",
                        UnmappableReason::FileLevelNoAnchor,
                    )
                })
                .collect(),
            resolver_choices: vec![ResolverAction::MoveToSummary; n],
            resolver_cursor: n - 1,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let text = buffer_text(&draw_resolver(&app));
        assert!(text.contains("> [x] Move to summary  file11.rs"), "{text}");
        assert!(text.contains("s: submit"), "footer: {text}");
        assert!(text.contains("first line second line"), "{text}");
    }

    #[test]
    fn resolver_renders_each_row_with_cursor_marker() {
        use crate::forge::submit::UnmappableReason;
        let mut app = make_pr_app();
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: Vec::new(),
            unmappable: vec![
                unmappable_item(
                    "src/lib.rs",
                    CommentType::from_id("issue"),
                    "needs fixing",
                    UnmappableReason::FileLevelNoAnchor,
                ),
                unmappable_item(
                    "img.png",
                    CommentType::from_id("note"),
                    "binary art",
                    UnmappableReason::BinaryFile,
                ),
            ],
            resolver_choices: vec![ResolverAction::MoveToSummary, ResolverAction::MoveToSummary],
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let buffer = draw_resolver(&app);
        let text = buffer_text(&buffer);
        assert!(
            text.contains("2 comments cannot be posted inline"),
            "title: {text}"
        );
        assert!(text.contains("src/lib.rs"));
        assert!(text.contains("img.png"));
        assert!(text.contains("Enter: toggle action"));
        // Cursor marker on row 0
        assert!(text.contains("> [x] Move to summary"));
    }

    #[test]
    fn resolver_row_uses_configured_label_and_omits_tag_for_untyped() {
        use crate::app::CommentTypeDefinition;
        use crate::forge::submit::UnmappableReason;
        let mut app = make_pr_app();
        app.comment_types = vec![CommentTypeDefinition {
            id: "note".to_string(),
            label: "\u{1F4AC} note".to_string(),
            definition: None,
            color: None,
        }];
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: Vec::new(),
            unmappable: vec![
                unmappable_item(
                    "img.png",
                    CommentType::from_id("note"),
                    "binary art",
                    UnmappableReason::BinaryFile,
                ),
                unmappable_item(
                    "src/lib.rs",
                    CommentType::None,
                    "untyped remark",
                    UnmappableReason::FileLevelNoAnchor,
                ),
            ],
            resolver_choices: vec![ResolverAction::MoveToSummary, ResolverAction::MoveToSummary],
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let text = buffer_text(&draw_resolver(&app));
        // The emoji spans two cells, so the buffer reads back with padding.
        assert!(text.contains("\u{1F4AC}"), "emoji in tag: {text}");
        assert!(text.contains("NOTE]"), "label tag: {text}");
        // Untyped comments render no tag at all — never a literal `[NONE]`.
        assert!(!text.contains("[NONE]"), "untyped tag leaked: {text}");
        assert!(text.contains("untyped remark"), "untyped row: {text}");
    }

    #[test]
    fn resolver_marks_omit_rows_with_empty_brackets() {
        use crate::forge::submit::UnmappableReason;
        let mut app = make_pr_app();
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: Vec::new(),
            unmappable: vec![unmappable_item(
                "x.rs",
                CommentType::from_id("note"),
                "n",
                UnmappableReason::FileLevelNoAnchor,
            )],
            resolver_choices: vec![ResolverAction::Omit],
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let buffer = draw_resolver(&app);
        let text = buffer_text(&buffer);
        assert!(text.contains("[ ] Omit"), "omit marker: {text}");
    }

    #[test]
    fn confirm_renders_event_and_counts_for_comment_submission() {
        let mut app = make_pr_app();
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: vec![inline(11), inline(12)],
            unmappable: Vec::new(),
            resolver_choices: Vec::new(),
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let buffer = draw_confirm(&app);
        let text = buffer_text(&buffer);
        assert!(text.contains("Submit review to GitHub?"), "title: {text}");
        assert!(text.contains("Event: Comment"), "event line: {text}");
        assert!(text.contains("Inline: 2"));
        assert!(text.contains("Head: abcdef0"));
        assert!(text.contains("[y]"));
        assert!(text.contains("[n]"));
        // No stale-head warning when current_pr_head matches
        assert!(!text.contains("Warning: this review targets"));
    }

    #[test]
    fn body_summary_ignores_locked_review_comments() {
        let mut app = make_pr_app();
        let mut old = Comment::new("old".to_string(), CommentType::from_id("note"), None);
        old.lifecycle_state = crate::model::comment::CommentLifecycleState::Submitted;
        app.session.review_comments.push(old);
        assert_eq!(body_summary_label(&app, 0), "empty");
        app.session.review_comments.push(Comment::new(
            "new".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        assert_eq!(body_summary_label(&app, 0), "1 review comment");
    }

    #[test]
    fn confirm_prompt_shows_the_first_key_bound_to_each_choice() {
        use crate::input::{Binding, Keymap};
        let mut app = make_pr_app();
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: vec![inline(11)],
            unmappable: Vec::new(),
            resolver_choices: Vec::new(),
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let text = buffer_text(&draw_confirm(&app));
        assert!(text.contains("[y] submit    [n] cancel"), "{text}");

        app.keymap = Keymap::build(
            app.leader_key,
            &[
                Binding::new(KeyContext::SubmitConfirm, "y", Action::None),
                Binding::new(KeyContext::SubmitConfirm, "Y", Action::None),
            ],
        )
        .0;
        let text = buffer_text(&draw_confirm(&app));
        assert!(text.contains("[Enter] submit    [n] cancel"), "{text}");
    }

    #[test]
    fn picker_footer_shows_rebound_keys_and_skips_unbound_ones() {
        use crate::input::{Binding, Keymap};
        let mut app = make_pr_app();
        app.keymap = Keymap::build(
            app.leader_key,
            &[
                Binding::new(KeyContext::SubmitPicker, "<CR>", Action::None),
                Binding::new(KeyContext::SubmitPicker, "o", Action::Select),
                Binding::new(KeyContext::SubmitPicker, "<Esc>", Action::None),
            ],
        )
        .0;
        let text = buffer_text(&draw_picker(&app));
        assert!(text.contains("o: submit"), "{text}");
        assert!(!text.contains("cancel"), "{text}");
    }

    #[test]
    fn confirm_shows_stale_head_warning_with_reload_option() {
        let mut app = make_pr_app();
        app.diff_area = Some(Rect::new(16, 9, 64, 14));
        app.current_pr_head = Some("ffff5678".to_string());
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::RequestChanges,
            mappable: vec![inline(11)],
            unmappable: Vec::new(),
            resolver_choices: Vec::new(),
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let buffer = draw_confirm(&app);
        let text = buffer_text(&buffer);
        assert!(text.contains("Event: Request changes"));
        assert!(
            text.contains("Current PR head: ffff567"),
            "latest head clipped:\n{text}"
        );
        assert!(
            text.contains("older PR revision"),
            "stale warning clipped:\n{text}"
        );
        assert!(
            text.contains("[y] submit    [n] cancel    [r] reload"),
            "choices clipped:\n{text}"
        );
    }

    #[test]
    fn azure_draft_confirmation_warns_that_comments_publish_immediately() {
        let mut app = make_pr_app_for(ForgeRepository::azure(
            "dev.azure.com",
            "org/project",
            "repo",
        ));
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Draft,
            mappable: vec![inline(11)],
            unmappable: Vec::new(),
            resolver_choices: Vec::new(),
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let text = buffer_text(&draw_confirm(&app));
        assert!(text.contains("Publish comments to Azure DevOps?"), "{text}");
        assert!(text.contains("publish your comments immediately"), "{text}");
        assert!(text.contains("[y] publish"), "{text}");
    }

    #[test]
    fn confirm_shows_pending_review_title_and_no_event_line_for_draft() {
        let mut app = make_pr_app();
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Draft,
            mappable: vec![inline(11)],
            unmappable: Vec::new(),
            resolver_choices: Vec::new(),
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let buffer = draw_confirm(&app);
        let text = buffer_text(&buffer);
        assert!(text.contains("Push pending GitHub review?"));
        // The "Event:" prefix should not appear for draft submissions
        assert!(!text.contains("Event: "), "draft body: {text}");
        assert!(text.contains("[y]"));
        assert!(text.contains("push draft"));
    }

    #[test]
    fn confirm_uses_gitlab_label_for_gitlab_draft() {
        let mut app = make_pr_app_for(ForgeRepository::gitlab("gitlab.com", "owner", "repo"));
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Draft,
            mappable: vec![inline(11)],
            unmappable: Vec::new(),
            resolver_choices: Vec::new(),
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let buffer = draw_confirm(&app);
        let text = buffer_text(&buffer);
        assert!(
            text.contains("Push pending GitLab review?"),
            "gitlab draft title: {text}"
        );
        assert!(text.contains("finish it in GitLab"), "gitlab body: {text}");
        assert!(!text.contains("GitHub"), "must not mention GitHub: {text}");
    }

    #[test]
    fn confirm_reflects_moved_to_summary_counts() {
        use crate::forge::submit::UnmappableReason;
        let mut app = make_pr_app();
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: vec![inline(11)],
            unmappable: vec![
                unmappable_item(
                    "a.rs",
                    CommentType::from_id("note"),
                    "x",
                    UnmappableReason::FileLevelNoAnchor,
                ),
                unmappable_item(
                    "b.rs",
                    CommentType::from_id("note"),
                    "y",
                    UnmappableReason::FileLevelNoAnchor,
                ),
            ],
            resolver_choices: vec![ResolverAction::MoveToSummary, ResolverAction::Omit],
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        let buffer = draw_confirm(&app);
        let text = buffer_text(&buffer);
        assert!(text.contains("Moved to summary: 1"), "counts: {text}");
        assert!(text.contains("Omitted: 1"));
    }

    fn one_row_app(body: &str) -> App {
        use crate::forge::submit::UnmappableReason;
        let mut app = make_pr_app();
        app.submit_state = Some(SubmitState {
            event: SubmitEvent::Comment,
            mappable: Vec::new(),
            unmappable: vec![unmappable_item(
                "x.rs",
                CommentType::from_id("note"),
                body,
                UnmappableReason::FileLevelNoAnchor,
            )],
            resolver_choices: vec![ResolverAction::Omit],
            resolver_cursor: 0,
            commit_id: "abcdef0123".to_string(),
            base_commit_id: None,
            skip_confirm: false,
        });
        app
    }

    #[test]
    fn resolver_wraps_cjk_rows_by_display_width_without_clipping() {
        // 40 double-width chars: the preview alone is 80 cells, wider than the
        // 82-cell modal list once the prefix is added, so it must wrap.
        let body = "漢".repeat(40);
        let app = one_row_app(&body);
        let text = buffer_text(&draw_resolver(&app));
        let shown = text.chars().filter(|c| *c == '漢').count();
        assert_eq!(shown, 40, "all CJK chars visible, none clipped: {text}");
    }

    #[test]
    fn resolver_clips_item_taller_than_list_instead_of_dropping_it() {
        let mut app = one_row_app("please handle this file");
        app.diff_area = Some(Rect::new(40, 1, 80, 21));
        let path = format!("{0}/{0}/{0}/{0}/{0}/lib.rs", "a".repeat(80));
        app.submit_state.as_mut().unwrap().unmappable[0].file = PathBuf::from(path);
        let text = buffer_text(&draw_resolver(&app));
        assert!(
            text.contains("> [ ] Omit"),
            "selected item disappeared: {text}"
        );
        assert!(text.contains("Esc: cancel"), "footer: {text}");
    }

    #[test]
    fn resolver_row_collapses_crlf_to_single_space() {
        let app = one_row_app("first line\r\nsecond line");
        let text = buffer_text(&draw_resolver(&app));
        assert!(text.contains("first line second line"), "crlf: {text}");
    }
}
