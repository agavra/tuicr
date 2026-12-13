//! Non-interactive review session commands.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::cli::{GuideCommand, LineSideArg, ReviewCommand};
use crate::config;
use crate::error::{Result, TuicrError};
use crate::model::comment::{self, CommentLifecycleState};
use crate::model::{
    ClearScope, Comment, CommentType, LineRange, LineSide, ReviewGuide, ReviewSession,
};
use crate::persistence::storage;
use crate::review_store::{
    AddCommentRequest, CommentTarget, RemoveReviewOutcome, ReviewPruneCriterion, ReviewStore,
    SessionCleanup, SessionRef, SessionSummary,
};
use crate::slug::Slug;

pub fn run(command: ReviewCommand) -> Result<()> {
    let mut stdout = io::stdout();
    run_with_writer(command, &mut stdout)
}

fn run_with_writer(command: ReviewCommand, out: &mut impl Write) -> Result<()> {
    match command {
        ReviewCommand::List { repo, all } => list_sessions(&repo, all, out),
        ReviewCommand::Add {
            session,
            input,
            repo,
            comment_type,
            file,
            line,
            end_line,
            side,
            username,
            content,
        } => add_comment(
            &session,
            &repo,
            AddCommentOptions {
                input,
                comment_type,
                file,
                line,
                end_line,
                side,
                username,
                content,
            },
            out,
        ),
        ReviewCommand::Comments { session, repo } => show_comments(&session, &repo, out),
        ReviewCommand::Delete {
            session,
            comment_id,
            repo,
        } => delete_comment(&session, &repo, &comment_id, out),
        ReviewCommand::Guide { command } => run_guide_command(command, out),
        ReviewCommand::Clearc { session, repo } => {
            clear_comments(&session, &repo, ClearScope::CommentsOnly, out)
        }
        ReviewCommand::Clear { session, repo } => {
            clear_comments(&session, &repo, ClearScope::CommentsAndReviewed, out)
        }
        ReviewCommand::Rm {
            session,
            repo,
            empty,
        } => remove_session(&session, &repo, empty, out),
        ReviewCommand::Prune {
            empty,
            older_than,
            repo,
            all,
            dry_run,
        } => prune_sessions(
            PruneOptions {
                empty,
                older_than,
                repo: repo.as_deref(),
                all,
                dry_run,
            },
            out,
        ),
    }
}

fn run_guide_command(command: GuideCommand, out: &mut impl Write) -> Result<()> {
    let store = ReviewStore::new();
    match command {
        GuideCommand::Set {
            session,
            repo,
            input,
        } => {
            let text = if input == "-" {
                let mut buf = String::new();
                io::Read::read_to_string(&mut io::stdin(), &mut buf)?;
                buf
            } else {
                std::fs::read_to_string(&input).map_err(|e| {
                    TuicrError::InvalidInput(format!("cannot read guide {input}: {e}"))
                })?
            };
            let guide =
                ReviewGuide::parse(&text).map_err(|e| TuicrError::InvalidInput(e.to_string()))?;
            let session_ref = resolve_session_ref(&store, &repo, &session)?;
            let saved = store.set_guide(&session_ref, Some(guide.clone()))?;
            let paths: Vec<&Path> = saved.files.keys().map(PathBuf::as_path).collect();
            let missing = if paths.is_empty() {
                Vec::new()
            } else {
                guide.missing_files(&paths)
            };
            serde_json::to_writer_pretty(
                &mut *out,
                &serde_json::json!({
                    "title": guide.title,
                    "sections": guide.sections.len(),
                    "missingFiles": missing,
                }),
            )?;
        }
        GuideCommand::Show { session, repo } => {
            let session_ref = resolve_session_ref(&store, &repo, &session)?;
            let session = store.get_review(&session_ref)?;
            serde_json::to_writer_pretty(&mut *out, &session.guide)?;
        }
        GuideCommand::Clear { session, repo } => {
            let session_ref = resolve_session_ref(&store, &repo, &session)?;
            store.set_guide(&session_ref, None)?;
            storage::delete_session_if_empty_and_inactive(session_ref.path())?;
            serde_json::to_writer_pretty(&mut *out, &serde_json::json!({ "cleared": true }))?;
        }
        GuideCommand::Prompt => {
            let custom = config::load_config()
                .ok()
                .and_then(|outcome| outcome.config)
                .and_then(|config| config.guide_prompt);
            write!(
                out,
                "{}",
                crate::app::guide::guide_prompt(custom.as_deref()).trim_end_matches('\n')
            )?;
        }
    }
    writeln!(out)?;
    Ok(())
}

fn clear_comments(
    session: &str,
    repo: &Path,
    scope: ClearScope,
    out: &mut impl Write,
) -> Result<()> {
    let store = ReviewStore::new();
    let session_ref = resolve_session_ref(&store, repo, session)?;
    let (cleared, unreviewed) = store.clear_comments(&session_ref, scope)?;
    storage::delete_session_if_empty_and_inactive(session_ref.path())?;
    serde_json::to_writer_pretty(
        &mut *out,
        &serde_json::json!({ "cleared": cleared, "unreviewed": unreviewed }),
    )?;
    writeln!(out)?;
    Ok(())
}

fn delete_comment(
    session: &str,
    repo: &Path,
    comment_id: &str,
    out: &mut impl Write,
) -> Result<()> {
    let store = ReviewStore::new();
    let session_ref = resolve_session_ref(&store, repo, session)?;
    if !store.delete_comment(&session_ref, comment_id)? {
        return Err(TuicrError::InvalidInput(format!(
            "no comment with id '{comment_id}' in session '{session}'"
        )));
    }
    storage::delete_session_if_empty_and_inactive(session_ref.path())?;
    serde_json::to_writer_pretty(&mut *out, &serde_json::json!({ "deleted": comment_id }))?;
    writeln!(out)?;
    Ok(())
}

fn list_sessions(repo: &Path, all: bool, out: &mut impl Write) -> Result<()> {
    let store = ReviewStore::new();
    let summaries = if all {
        store.list_all_sessions()?
    } else {
        store.list_sessions_for_repo(repo)?
    };
    let output: Vec<_> = summaries
        .into_iter()
        .map(SessionSummaryOutput::from)
        .collect();
    serde_json::to_writer_pretty(&mut *out, &output)?;
    writeln!(out)?;
    Ok(())
}

struct AddCommentOptions {
    input: Option<String>,
    comment_type: String,
    file: Option<PathBuf>,
    line: Option<u32>,
    end_line: Option<u32>,
    side: LineSideArg,
    username: Option<String>,
    content: Option<String>,
}

fn add_comment(
    session: &str,
    repo: &Path,
    options: AddCommentOptions,
    out: &mut impl Write,
) -> Result<()> {
    let store = ReviewStore::new();
    let session_ref = resolve_session_ref(&store, repo, session)?;
    let request_parts = build_add_request_parts(options)?;
    let target = request_parts.target;
    let comment_type = CommentType::from_id(&request_parts.comment_type);
    // One config read serves both the type check and the author fallback.
    let config = config::load_config()
        .ok()
        .and_then(|outcome| outcome.config);
    if let Some(warning) = unknown_comment_type_warning(&comment_type, config.as_ref()) {
        eprintln!("{warning}");
    }
    let author = resolve_cli_author(request_parts.username, config.as_ref());
    let comment = store.add_comment(
        &session_ref,
        AddCommentRequest {
            target: target.clone(),
            content: request_parts.content,
            comment_type,
            author,
            commit_id: None,
        },
    )?;
    let output = CommentOutput::from_target(&target, &comment);
    serde_json::to_writer_pretty(&mut *out, &output)?;
    writeln!(out)?;
    Ok(())
}

struct AddRequestParts {
    target: CommentTarget,
    comment_type: String,
    content: String,
    username: Option<String>,
}

/// Resolve the author for a CLI-authored comment.
///
/// Priority: explicit `--username` / JSON `username` ► config `username` ►
/// `Comment::DEFAULT_AUTHOR`. Trims whitespace so `--username " "` doesn't
/// produce an awkward all-whitespace badge.
fn resolve_cli_author(explicit: Option<String>, config: Option<&config::AppConfig>) -> String {
    if let Some(name) = explicit.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return name.to_string();
    }
    if let Some(name) = config
        .and_then(|cfg| cfg.username.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_string();
    }
    comment::DEFAULT_AUTHOR.to_string()
}

/// Warn when `--type` names a type that no `comment_types` entry defines.
///
/// `CommentType::from_id` turns any non-empty id into `Custom`, so a typo is
/// indistinguishable from a configured type: it is stored, exported as
/// `**[TYPO]**`, and shown with no badge in the TUI. Warning rather than
/// rejecting keeps the CLI usable when `comment_types` is unset — the default,
/// under which every id but `none` is technically undefined — and keeps
/// scripted callers from breaking on a config change they don't control.
fn unknown_comment_type_warning(
    comment_type: &CommentType,
    config: Option<&config::AppConfig>,
) -> Option<String> {
    if comment_type.is_none() {
        return None;
    }
    let configured = config.and_then(|cfg| cfg.comment_types.as_deref())?;
    if configured
        .iter()
        .any(|definition| definition.id == comment_type.id())
    {
        return None;
    }
    let known: Vec<&str> = configured
        .iter()
        .map(|definition| definition.id.as_str())
        .collect();
    Some(format!(
        "Warning: comment type '{}' is not configured; known types: {}",
        comment_type.id(),
        known.join(", ")
    ))
}

fn build_add_request_parts(options: AddCommentOptions) -> Result<AddRequestParts> {
    let mut comment_type = options.comment_type;
    let mut content = options.content;
    let mut file = options.file;
    let mut line = options.line;
    let mut end_line = options.end_line;
    let mut side = options.side;
    let mut username = options.username;
    let mut target = None;

    if let Some(input) = options.input {
        let payload = parse_add_payload(&read_json_input(&input)?)?;
        if let Some(payload_comment_type) = payload.comment_type {
            comment_type = payload_comment_type;
        }
        if payload.content.is_some() {
            content = payload.content;
        }
        if payload.username.is_some() {
            username = payload.username;
        }
        if let Some(payload_target) = payload.target {
            target = Some(payload_target.into_comment_target()?);
        } else {
            if let Some(payload_file) = payload.file {
                file = Some(payload_file);
            }
            if payload.line.is_some() || payload.start_line.is_some() {
                line = payload.line.or(payload.start_line);
            }
            if let Some(payload_end_line) = payload.end_line {
                end_line = Some(payload_end_line);
            }
            if let Some(payload_side) = payload.side {
                side = parse_line_side(&payload_side)?;
            }
        }
    }

    let content = content.ok_or_else(|| {
        TuicrError::InvalidInput(
            "comment text is required either as COMMENT or JSON field `content`".to_string(),
        )
    })?;
    let target = match target {
        Some(target) => target,
        None => build_comment_target(file, line, end_line, side)?,
    };

    Ok(AddRequestParts {
        target,
        comment_type,
        content,
        username,
    })
}

fn read_json_input(input: &str) -> Result<String> {
    if input == "-" {
        let mut contents = String::new();
        io::stdin().read_to_string(&mut contents)?;
        return Ok(contents);
    }
    if let Some(path) = input.strip_prefix('@') {
        return fs::read_to_string(path).map_err(TuicrError::Io);
    }
    Ok(input.to_string())
}

fn parse_add_payload(input: &str) -> Result<AddCommentPayload> {
    serde_json::from_str(input)
        .map_err(|err| TuicrError::InvalidInput(format!("invalid JSON review payload: {err}")))
}

#[derive(Debug, Deserialize)]
struct AddCommentPayload {
    #[serde(default, alias = "type")]
    comment_type: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    target: Option<JsonCommentTarget>,
    #[serde(default)]
    file: Option<PathBuf>,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    start_line: Option<u32>,
    #[serde(default)]
    end_line: Option<u32>,
    #[serde(default)]
    side: Option<String>,
    #[serde(default, alias = "author")]
    username: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JsonCommentTarget {
    #[serde(default, rename = "type", alias = "kind")]
    target_type: Option<String>,
    #[serde(default)]
    file: Option<PathBuf>,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    start_line: Option<u32>,
    #[serde(default)]
    end_line: Option<u32>,
    #[serde(default)]
    side: Option<String>,
}

impl JsonCommentTarget {
    fn into_comment_target(self) -> Result<CommentTarget> {
        let side = match self.side {
            Some(side) => parse_line_side(&side)?,
            None => LineSideArg::New,
        };
        let inferred_type = match (
            self.file.as_ref(),
            self.line,
            self.start_line,
            self.end_line,
        ) {
            (None, None, None, None) => Ok("review"),
            (None, _, _, _) => Err(TuicrError::InvalidInput(
                "target.file is required when a nested target includes line fields".to_string(),
            )),
            (Some(_), None, None, None) => Ok("file"),
            (Some(_), None, None, Some(_)) => Err(TuicrError::InvalidInput(
                "target.end_line requires target.line or target.start_line".to_string(),
            )),
            (Some(_), _, _, Some(_)) => Ok("line_range"),
            (Some(_), _, _, None) => Ok("line"),
        }?;
        let target_type = self
            .target_type
            .unwrap_or_else(|| inferred_type.to_string())
            .replace('-', "_")
            .to_ascii_lowercase();

        match target_type.as_str() {
            "review" => Ok(CommentTarget::Review),
            "file" => Ok(CommentTarget::File {
                path: required_file(self.file, "target.file")?,
            }),
            "line" => Ok(CommentTarget::Line {
                path: required_file(self.file, "target.file")?,
                line: required_line(self.line.or(self.start_line), "target.line")?,
                side: line_side_arg_to_model(side),
            }),
            "line_range" | "range" => Ok(CommentTarget::LineRange {
                path: required_file(self.file, "target.file")?,
                range: LineRange::new(
                    required_line(self.line.or(self.start_line), "target.start_line")?,
                    required_line(self.end_line, "target.end_line")?,
                ),
                side: line_side_arg_to_model(side),
            }),
            other => Err(TuicrError::InvalidInput(format!(
                "unknown JSON target type '{other}'"
            ))),
        }
    }
}

fn required_file(path: Option<PathBuf>, name: &str) -> Result<PathBuf> {
    path.ok_or_else(|| TuicrError::InvalidInput(format!("{name} is required")))
}

fn required_line(line: Option<u32>, name: &str) -> Result<u32> {
    let line = line.ok_or_else(|| TuicrError::InvalidInput(format!("{name} is required")))?;
    validate_line(line, name)?;
    Ok(line)
}

fn parse_line_side(side: &str) -> Result<LineSideArg> {
    match side.to_ascii_lowercase().as_str() {
        "old" => Ok(LineSideArg::Old),
        "new" => Ok(LineSideArg::New),
        other => Err(TuicrError::InvalidInput(format!(
            "unknown side '{other}', expected 'old' or 'new'"
        ))),
    }
}

fn line_side_arg_to_model(side: LineSideArg) -> LineSide {
    match side {
        LineSideArg::Old => LineSide::Old,
        LineSideArg::New => LineSide::New,
    }
}

fn show_comments(session: &str, repo: &Path, out: &mut impl Write) -> Result<()> {
    let store = ReviewStore::new();
    let session_ref = resolve_session_ref(&store, repo, session)?;
    let session = store.get_review(&session_ref)?;
    let comments = collect_comments(&session);
    serde_json::to_writer_pretty(&mut *out, &comments)?;
    writeln!(out)?;
    Ok(())
}

fn remove_session(session: &str, repo: &Path, empty: bool, out: &mut impl Write) -> Result<()> {
    let store = ReviewStore::new();
    remove_session_with_store(&store, session, repo, empty, out)
}

fn remove_session_with_store(
    store: &ReviewStore,
    session: &str,
    repo: &Path,
    empty: bool,
    out: &mut impl Write,
) -> Result<()> {
    let session_ref = resolve_session_ref(store, repo, session)?;
    let removed = match store.remove_review(&session_ref, empty)? {
        RemoveReviewOutcome::Removed(entry) => vec![SessionCleanupOutput::from(entry)],
        RemoveReviewOutcome::NotEmpty => Vec::new(),
        RemoveReviewOutcome::Active => {
            return Err(TuicrError::InvalidInput(format!(
                "session '{session}' is active; close its TUI before deleting it"
            )));
        }
        RemoveReviewOutcome::NotFound => {
            return Err(TuicrError::InvalidInput(format!(
                "session '{}' does not exist",
                session_ref.path().display()
            )));
        }
    };
    write_cleanup_output(out, &removed)
}

struct PruneOptions<'a> {
    empty: bool,
    older_than: Option<Duration>,
    repo: Option<&'a Path>,
    all: bool,
    dry_run: bool,
}

fn prune_sessions(options: PruneOptions<'_>, out: &mut impl Write) -> Result<()> {
    let store = ReviewStore::new();
    prune_sessions_with_store(&store, options, out)
}

fn prune_sessions_with_store(
    store: &ReviewStore,
    options: PruneOptions<'_>,
    out: &mut impl Write,
) -> Result<()> {
    let criterion = match (options.empty, options.older_than) {
        (true, None) => ReviewPruneCriterion::Empty,
        (false, Some(duration)) => {
            let age = chrono::Duration::from_std(duration).map_err(|_| {
                TuicrError::InvalidInput("duration is too large to represent".to_string())
            })?;
            let cutoff = Utc::now().checked_sub_signed(age).ok_or_else(|| {
                TuicrError::InvalidInput(
                    "--older-than gives a date outside the supported range".to_string(),
                )
            })?;
            ReviewPruneCriterion::UpdatedBefore(cutoff)
        }
        _ => {
            return Err(TuicrError::InvalidInput(
                "choose exactly one of --empty or --older-than".to_string(),
            ));
        }
    };
    let selector = if options.all {
        None
    } else {
        Some(options.repo.unwrap_or_else(|| Path::new(".")))
    };
    let removed = store.prune_reviews(selector, criterion, options.dry_run)?;
    let output: Vec<_> = removed
        .into_iter()
        .map(SessionCleanupOutput::from)
        .collect();
    write_cleanup_output(out, &output)
}

fn write_cleanup_output(out: &mut impl Write, output: &[SessionCleanupOutput]) -> Result<()> {
    serde_json::to_writer_pretty(&mut *out, output)?;
    writeln!(out)?;
    Ok(())
}

fn resolve_session_ref(store: &ReviewStore, repo: &Path, session: &str) -> Result<SessionRef> {
    let direct_path = PathBuf::from(session);
    if direct_path.exists() || direct_path.is_absolute() || session.ends_with(".json") {
        return Ok(SessionRef::from_path(direct_path));
    }

    // PR sessions are keyed by forge coordinates, not a local checkout, so they
    // resolve from the manifest by slug rather than the per-repo listing.
    if matches!(session.parse::<Slug>(), Ok(Slug::Pr(_))) {
        return match store.resolve_pr_session(session)? {
            Some(session_ref) => Ok(session_ref),
            None => Err(TuicrError::InvalidInput(format!(
                "no PR session found for '{session}'. Run `tuicr review list --all` to see available sessions."
            ))),
        };
    }

    let matches: Vec<_> = store
        .list_sessions_for_repo(repo)?
        .into_iter()
        .filter(|summary| summary.slug == session)
        .collect();
    match matches.as_slice() {
        [summary] => Ok(summary.session_ref.clone()),
        [] => Err(TuicrError::InvalidInput(format!(
            "session '{session}' was not found for repo {}. Run `tuicr review list --repo {}` to see available sessions.",
            repo.display(),
            repo.display()
        ))),
        _ => Err(TuicrError::InvalidInput(format!(
            "session '{session}' is ambiguous for repo {}",
            repo.display()
        ))),
    }
}

fn build_comment_target(
    file: Option<PathBuf>,
    line: Option<u32>,
    end_line: Option<u32>,
    side: LineSideArg,
) -> Result<CommentTarget> {
    let side = match side {
        LineSideArg::Old => LineSide::Old,
        LineSideArg::New => LineSide::New,
    };

    match (file, line, end_line) {
        (None, None, None) => Ok(CommentTarget::Review),
        (Some(path), None, None) => Ok(CommentTarget::File { path }),
        (Some(path), Some(line), None) => {
            validate_line(line, "--line")?;
            Ok(CommentTarget::Line { path, line, side })
        }
        (Some(path), Some(start), Some(end)) => {
            validate_line(start, "--line")?;
            validate_line(end, "--end-line")?;
            Ok(CommentTarget::LineRange {
                path,
                range: LineRange::new(start, end),
                side,
            })
        }
        (None, Some(_), _) => Err(TuicrError::InvalidInput(
            "--line requires --target-file for review comments".to_string(),
        )),
        (None, None, Some(_)) => Err(TuicrError::InvalidInput(
            "--end-line requires --line and --target-file".to_string(),
        )),
        (Some(_), None, Some(_)) => Err(TuicrError::InvalidInput(
            "--end-line requires --line".to_string(),
        )),
    }
}

fn validate_line(line: u32, name: &str) -> Result<()> {
    if line == 0 {
        return Err(TuicrError::InvalidInput(format!(
            "{name} must be greater than zero"
        )));
    }
    Ok(())
}

fn collect_comments(session: &ReviewSession) -> Vec<CommentOutput> {
    let mut comments = Vec::new();
    for comment in &session.review_comments {
        comments.push(CommentOutput::from_parts(
            "review".to_string(),
            None,
            None,
            None,
            None,
            comment,
        ));
    }

    let mut files: Vec<_> = session.files.iter().collect();
    files.sort_by_key(|(path, _)| path.as_os_str().to_os_string());
    for (path, review) in files {
        let path_display = path.to_string_lossy().to_string();
        for comment in &review.file_comments {
            comments.push(CommentOutput::from_parts(
                path_display.clone(),
                Some(path_display.clone()),
                None,
                None,
                None,
                comment,
            ));
        }

        let mut line_comments: Vec<_> = review.line_comments.iter().collect();
        line_comments.sort_by_key(|(line, _)| *line);
        for (line, line_comments) in line_comments {
            for comment in line_comments {
                let (start_line, end_line) = comment
                    .line_range
                    .map(|range| (range.start, range.end))
                    .unwrap_or((*line, *line));
                let location = line_location(&path_display, start_line, end_line, comment.side);
                comments.push(CommentOutput::from_parts(
                    location,
                    Some(path_display.clone()),
                    Some(start_line),
                    Some(end_line),
                    comment.side,
                    comment,
                ));
            }
        }
    }

    comments
}

fn line_location(path: &str, start_line: u32, end_line: u32, side: Option<LineSide>) -> String {
    let line = if start_line == end_line {
        start_line.to_string()
    } else {
        format!("{start_line}-{end_line}")
    };
    match side {
        Some(LineSide::Old) => format!("{path}:{line} [old]"),
        _ => format!("{path}:{line}"),
    }
}

fn target_location(target: &CommentTarget) -> String {
    match target {
        CommentTarget::Review => "review".to_string(),
        CommentTarget::File { path } => path.display().to_string(),
        CommentTarget::Line { path, line, side } => {
            line_location(&path.to_string_lossy(), *line, *line, Some(*side))
        }
        CommentTarget::LineRange { path, range, side } => {
            line_location(&path.to_string_lossy(), range.start, range.end, Some(*side))
        }
    }
}

fn side_id(side: Option<LineSide>) -> Option<&'static str> {
    match side {
        Some(LineSide::Old) => Some("old"),
        Some(LineSide::New) => Some("new"),
        None => None,
    }
}

fn lifecycle_id(state: CommentLifecycleState) -> &'static str {
    match state {
        CommentLifecycleState::LocalDraft => "local_draft",
        CommentLifecycleState::PushedDraft => "pushed_draft",
        CommentLifecycleState::Submitted => "submitted",
    }
}

#[derive(Debug, Serialize)]
struct SessionSummaryOutput {
    slug: String,
    kind: &'static str,
    path: String,
    updated_at: String,
    comment_count: usize,
    reviewed_count: usize,
    file_count: usize,
    anchor: String,
    active: bool,
}

impl From<SessionSummary> for SessionSummaryOutput {
    fn from(summary: SessionSummary) -> Self {
        Self {
            slug: summary.slug,
            kind: summary.kind.id(),
            path: summary.session_ref.path().display().to_string(),
            updated_at: summary.updated_at.to_rfc3339(),
            comment_count: summary.comment_count,
            reviewed_count: summary.reviewed_count,
            file_count: summary.file_count,
            anchor: summary.anchor,
            active: summary.active,
        }
    }
}

#[derive(Debug, Serialize)]
struct SessionCleanupOutput {
    slug: String,
    path: String,
    updated_at: String,
    active: bool,
}

impl From<SessionCleanup> for SessionCleanupOutput {
    fn from(entry: SessionCleanup) -> Self {
        Self {
            slug: entry.slug,
            path: entry.path.display().to_string(),
            updated_at: entry.updated_at.to_rfc3339(),
            active: entry.active,
        }
    }
}

#[derive(Debug, Serialize)]
struct CommentOutput {
    id: String,
    location: String,
    path: Option<String>,
    start_line: Option<u32>,
    end_line: Option<u32>,
    side: Option<&'static str>,
    comment_type: String,
    author: String,
    lifecycle_state: &'static str,
    created_at: String,
    content: String,
}

impl CommentOutput {
    fn from_target(target: &CommentTarget, comment: &Comment) -> Self {
        let (path, start_line, end_line, side) = match target {
            CommentTarget::Review => (None, None, None, None),
            CommentTarget::File { path } => (Some(path.display().to_string()), None, None, None),
            CommentTarget::Line { path, line, side } => (
                Some(path.display().to_string()),
                Some(*line),
                Some(*line),
                Some(*side),
            ),
            CommentTarget::LineRange { path, range, side } => (
                Some(path.display().to_string()),
                Some(range.start),
                Some(range.end),
                Some(*side),
            ),
        };
        Self::from_parts(
            target_location(target),
            path,
            start_line,
            end_line,
            side,
            comment,
        )
    }

    fn from_parts(
        location: String,
        path: Option<String>,
        start_line: Option<u32>,
        end_line: Option<u32>,
        side: Option<LineSide>,
        comment: &Comment,
    ) -> Self {
        Self {
            id: comment.id.clone(),
            location,
            path,
            start_line,
            end_line,
            side: side_id(side),
            comment_type: comment.comment_type.id().to_string(),
            author: comment.author.clone(),
            lifecycle_state: lifecycle_id(comment.lifecycle_state),
            created_at: comment.created_at.to_rfc3339(),
            content: comment.content.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    use crate::model::{FileStatus, SessionDiffSource};

    fn test_session(repo_path: PathBuf) -> ReviewSession {
        let mut session = ReviewSession::new(
            repo_path,
            "abc1234".to_string(),
            Some("main".to_string()),
            SessionDiffSource::WorkingTree,
        );
        session.add_file(PathBuf::from("src/main.rs"), FileStatus::Modified, 0);
        session
    }

    #[test]
    fn should_build_review_comment_target_by_default() {
        let target = build_comment_target(None, None, None, LineSideArg::New).unwrap();
        assert!(matches!(target, CommentTarget::Review));
    }

    #[test]
    fn should_build_line_range_comment_target() {
        let target = build_comment_target(
            Some(PathBuf::from("src/main.rs")),
            Some(12),
            Some(10),
            LineSideArg::Old,
        )
        .unwrap();

        assert!(matches!(
            target,
            CommentTarget::LineRange {
                range: LineRange { start: 10, end: 12 },
                side: LineSide::Old,
                ..
            }
        ));
    }

    #[test]
    fn should_reject_zero_line() {
        let err = build_comment_target(
            Some(PathBuf::from("src/main.rs")),
            Some(0),
            None,
            LineSideArg::New,
        )
        .unwrap_err();
        assert!(matches!(err, TuicrError::InvalidInput(_)));
    }

    #[test]
    fn should_build_add_request_from_flat_json_payload() {
        let parts = build_add_request_parts(AddCommentOptions {
            input: Some(
                r#"{"file":"src/main.rs","line":42,"side":"old","type":"issue","content":"fix it"}"#
                    .to_string(),
            ),
            comment_type: "note".to_string(),
            file: None,
            line: None,
            end_line: None,
            side: LineSideArg::New,
            username: None,
            content: None,
        })
        .unwrap();

        assert_eq!(parts.comment_type, "issue");
        assert_eq!(parts.content, "fix it");
        assert!(matches!(
            parts.target,
            CommentTarget::Line {
                path,
                line: 42,
                side: LineSide::Old,
            } if path.as_path() == Path::new("src/main.rs")
        ));
    }

    #[test]
    fn should_reject_inferred_nested_line_target_without_file() {
        let result = build_add_request_parts(AddCommentOptions {
            input: Some(r#"{"content":"mis-scoped","target":{"line":42}}"#.to_string()),
            comment_type: "note".to_string(),
            file: None,
            line: None,
            end_line: None,
            side: LineSideArg::New,
            username: None,
            content: None,
        });

        assert!(
            matches!(result, Err(TuicrError::InvalidInput(message)) if message.contains("target.file")),
            "malformed nested target was accepted or returned the wrong error"
        );
    }

    #[test]
    fn should_reject_inferred_nested_end_line_without_start_line() {
        let result = build_add_request_parts(AddCommentOptions {
            input: Some(
                r#"{"content":"mis-scoped","target":{"file":"src/main.rs","end_line":42}}"#
                    .to_string(),
            ),
            comment_type: "note".to_string(),
            file: None,
            line: None,
            end_line: None,
            side: LineSideArg::New,
            username: None,
            content: None,
        });

        assert!(
            matches!(result, Err(TuicrError::InvalidInput(message)) if message.contains("target.end_line")),
            "malformed nested target was accepted or returned the wrong error"
        );
    }

    #[test]
    fn should_build_add_request_from_nested_json_payload() {
        let parts = build_add_request_parts(AddCommentOptions {
            input: Some(
                r#"{"comment_type":"suggestion","content":"collapse this","target":{"type":"line_range","file":"src/main.rs","start_line":5,"end_line":7}}"#
                    .to_string(),
            ),
            comment_type: "note".to_string(),
            file: None,
            line: None,
            end_line: None,
            side: LineSideArg::New,
            username: None,
            content: None,
        })
        .unwrap();

        assert_eq!(parts.comment_type, "suggestion");
        assert!(matches!(
            parts.target,
            CommentTarget::LineRange {
                range: LineRange { start: 5, end: 7 },
                side: LineSide::New,
                ..
            }
        ));
    }

    fn save_pr_session(store: &ReviewStore) -> SessionRef {
        use crate::forge::traits::{ForgeRepository, PrSessionKey};

        let key = PrSessionKey::new(
            ForgeRepository::github("github.com", "slatedb", "slatedb"),
            1745,
            "43e3566924690c06a45b2177b4dd2df59a0f09c6".to_string(),
        );
        let mut session = ReviewSession::new(
            PathBuf::from("forge:github.com/slatedb/slatedb"),
            key.head_sha.clone(),
            Some("reviews".to_string()),
            SessionDiffSource::PullRequest,
        );
        session.pr_session_key = Some(key);
        store.save_review(&session).unwrap()
    }

    #[test]
    fn should_find_pr_session_by_repo_coordinate() {
        let temp = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        let session_ref = save_pr_session(&store);

        // A bare repo coordinate surfaces the PR session and emits its slug.
        let listed = store
            .list_sessions_for_repo(Path::new("slatedb/slatedb"))
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].slug, "gh:slatedb/slatedb/pr/1745");
        assert_eq!(listed[0].kind, crate::review_store::SessionKind::Pr);

        // The emitted slug resolves the same way regardless of --repo.
        let resolved =
            resolve_session_ref(&store, Path::new("slatedb/slatedb"), &listed[0].slug).unwrap();
        assert_eq!(resolved, session_ref);
    }

    #[test]
    fn should_match_pr_session_via_forge_repo_path_coordinate() {
        let temp = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        save_pr_session(&store);

        // The `forge:host/owner/repo` form (as stored on disk) also resolves.
        let listed = store
            .list_sessions_for_repo(Path::new("forge:github.com/slatedb/slatedb"))
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].slug, "gh:slatedb/slatedb/pr/1745");
    }

    #[test]
    fn should_not_match_pr_session_for_unrelated_repo() {
        let temp = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        save_pr_session(&store);

        assert!(
            store
                .list_sessions_for_repo(Path::new("other/project"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn should_list_pr_session_in_list_all() {
        let temp = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        save_pr_session(&store);

        let all = store.list_all_sessions().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].slug, "gh:slatedb/slatedb/pr/1745");
    }

    #[test]
    fn should_resolve_pr_session_by_slug_without_repo() {
        let temp = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        let session_ref = save_pr_session(&store);

        // PR slugs are self-contained: `--repo` is irrelevant.
        let resolved =
            resolve_session_ref(&store, Path::new("."), "gh:slatedb/slatedb/pr/1745").unwrap();
        assert_eq!(resolved, session_ref);
    }

    #[test]
    fn should_error_for_unknown_pr_slug() {
        let temp = tempdir().unwrap();
        let reviews = temp.path().join("reviews");
        let store = ReviewStore::with_reviews_dir(&reviews);
        let err = resolve_session_ref(&store, Path::new("."), "gh:nope/nope/pr/9999").unwrap_err();
        assert!(matches!(err, TuicrError::InvalidInput(_)));
    }

    #[test]
    fn should_list_add_and_show_comments() {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let reviews = temp.path().join("reviews");
        let store = ReviewStore::with_reviews_dir(&reviews);
        let session = test_session(repo.clone());
        let session_ref = store.save_review(&session).unwrap();

        let mut out = Vec::new();
        let sessions = store.list_sessions_for_repo(&repo).unwrap();
        assert_eq!(sessions.len(), 1);
        let slug = sessions[0].slug.clone();

        let resolved = resolve_session_ref(&store, &repo, &slug).unwrap();
        assert_eq!(resolved, session_ref);

        let comment = store
            .add_comment(
                &resolved,
                AddCommentRequest {
                    target: CommentTarget::Line {
                        path: PathBuf::from("src/main.rs"),
                        line: 42,
                        side: LineSide::New,
                    },
                    content: "check this".to_string(),
                    comment_type: CommentType::from_id("issue"),
                    author: "review-agent".to_string(),
                    commit_id: None,
                },
            )
            .unwrap();

        let loaded = store.get_review(&session_ref).unwrap();
        let comments = collect_comments(&loaded);
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].id, comment.id);
        assert_eq!(comments[0].location, "src/main.rs:42");
        assert_eq!(comments[0].comment_type, "issue");
        assert_eq!(comments[0].author, "review-agent");

        show_comments(&session_ref.path().display().to_string(), &repo, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value[0]["comment_type"], "issue");
        assert_eq!(value[0]["author"], "review-agent");
        assert_eq!(value[0]["location"], "src/main.rs:42");
        assert_eq!(value[0]["content"], "check this");
    }

    /// Every CLI command that can empty a session must leave it in place
    /// while a running tuicr has it open (#769).
    #[test]
    fn should_keep_an_open_session_when_any_cli_command_empties_it() {
        type MakeCommand = fn(String, String, PathBuf) -> ReviewCommand;
        let cases: [(&str, MakeCommand); 3] = [
            ("delete", |session, comment_id, repo| {
                ReviewCommand::Delete {
                    session,
                    comment_id,
                    repo,
                }
            }),
            ("clearc", |session, _, repo| ReviewCommand::Clearc {
                session,
                repo,
            }),
            ("clear", |session, _, repo| ReviewCommand::Clear {
                session,
                repo,
            }),
        ];
        for (name, make_command) in cases {
            // given — a session with one comment, open in a running TUI
            let temp = tempdir().unwrap();
            let repo = temp.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            let reviews = temp.path().join("reviews");
            storage::set_test_reviews_dir(Some(reviews.clone()));
            let store = ReviewStore::with_reviews_dir(&reviews);
            let session = test_session(repo.clone());
            let session_ref = store.save_review(&session).unwrap();
            let comment = store
                .add_comment(
                    &session_ref,
                    AddCommentRequest {
                        target: CommentTarget::Review,
                        content: "question?".to_string(),
                        comment_type: CommentType::from_id("note"),
                        author: "reviewer".to_string(),
                        commit_id: None,
                    },
                )
                .unwrap();
            storage::mark_session_active_in_dir(&session, session_ref.path(), &reviews).unwrap();
            let session_arg = session_ref.path().display().to_string();

            // when — an agent removes the last comment through the CLI
            let result = run_with_writer(
                make_command(session_arg, comment.id, repo.clone()),
                &mut Vec::new(),
            );

            // then — the file stays, so the TUI and the agent keep sharing it
            let kept = session_ref.path().exists();
            storage::set_test_reviews_dir(None);
            result.unwrap_or_else(|e| panic!("review {name} failed: {e}"));
            assert!(kept, "review {name} must keep an open session");
            assert!(
                store
                    .get_review(&session_ref)
                    .unwrap()
                    .review_comments
                    .is_empty(),
                "review {name} must still remove the comment"
            );
        }
    }

    fn config_with_types(ids: &[&str]) -> config::AppConfig {
        config::AppConfig {
            comment_types: Some(
                ids.iter()
                    .map(|id| config::CommentTypeConfig {
                        id: (*id).to_string(),
                        ..Default::default()
                    })
                    .collect(),
            ),
            ..Default::default()
        }
    }

    #[test]
    fn should_warn_when_type_is_not_configured() {
        // given a config declaring note and issue
        let config = config_with_types(&["note", "issue"]);

        // when a typo slips through
        let warning = unknown_comment_type_warning(&CommentType::from_id("isue"), Some(&config));

        // then the id and the valid ids are both named
        let warning = warning.expect("an unconfigured type should warn");
        assert!(warning.contains("'isue'"), "got {warning}");
        assert!(warning.contains("note, issue"), "got {warning}");
    }

    #[test]
    fn should_not_warn_for_a_configured_type() {
        let config = config_with_types(&["note", "issue"]);
        assert!(
            unknown_comment_type_warning(&CommentType::from_id("issue"), Some(&config)).is_none()
        );
    }

    #[test]
    fn should_not_warn_when_comment_types_are_unconfigured() {
        // `comment_types` is unset by default, which leaves every id but
        // `none` undefined. Warning there would fire on every typed comment
        // the agent skill documents, so an absent list means no opinion.
        assert!(unknown_comment_type_warning(&CommentType::from_id("issue"), None).is_none());
        assert!(
            unknown_comment_type_warning(
                &CommentType::from_id("issue"),
                Some(&config::AppConfig::default())
            )
            .is_none()
        );
    }

    #[test]
    fn should_not_warn_for_the_untyped_default() {
        // `--type none` is always valid and never carries a badge.
        let config = config_with_types(&["issue"]);
        assert!(
            unknown_comment_type_warning(&CommentType::from_id("none"), Some(&config)).is_none()
        );
    }

    #[test]
    fn should_still_store_a_comment_whose_type_is_unconfigured() {
        // given a session and a type no config declares
        let dir = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(dir.path());
        let session = test_session(PathBuf::from("/tmp/repo"));
        let session_ref = store.save_review(&session).unwrap();

        // when
        let comment = store
            .add_comment(
                &session_ref,
                AddCommentRequest {
                    target: CommentTarget::File {
                        path: PathBuf::from("src/main.rs"),
                    },
                    content: "body".to_string(),
                    comment_type: CommentType::from_id("isue"),
                    author: "Codex".to_string(),
                    commit_id: None,
                },
            )
            .expect("an unconfigured type must not block the write");

        // then the warning is advisory only — the comment is still stored
        assert_eq!(comment.comment_type.id(), "isue");
    }

    #[test]
    fn should_include_author_in_add_comment_output() {
        let comment = Comment::new(
            "check this".to_string(),
            CommentType::from_id("issue"),
            Some(LineSide::New),
        )
        .with_author("review-agent");
        let value = serde_json::to_value(CommentOutput::from_target(
            &CommentTarget::Line {
                path: PathBuf::from("src/main.rs"),
                line: 42,
                side: LineSide::New,
            },
            &comment,
        ))
        .unwrap();
        assert_eq!(value["author"], "review-agent");
    }

    #[test]
    fn should_remove_session_and_emit_json() {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        let session = test_session(repo.clone());
        let session_ref = store.save_review(&session).unwrap();
        let slug = store.list_sessions_for_repo(&repo).unwrap()[0].slug.clone();
        let mut out = Vec::new();

        remove_session_with_store(&store, &slug, &repo, false, &mut out).unwrap();

        let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(value[0]["slug"], slug);
        assert_eq!(value[0]["path"], session_ref.path().display().to_string());
        assert_eq!(value[0]["active"], false);
        assert!(!session_ref.path().exists());
    }

    #[test]
    fn should_emit_empty_array_when_empty_protects_session() {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        let mut session = test_session(repo.clone());
        session.review_comments.push(Comment::new(
            "keep me".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        let session_ref = store.save_review(&session).unwrap();
        let slug = store.list_sessions_for_repo(&repo).unwrap()[0].slug.clone();
        let mut out = Vec::new();

        remove_session_with_store(&store, &slug, &repo, true, &mut out).unwrap();

        let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(value, serde_json::json!([]));
        assert!(session_ref.path().exists());
    }

    #[test]
    fn should_reject_active_session() {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let reviews_dir = temp.path().join("reviews");
        let store = ReviewStore::with_reviews_dir(&reviews_dir);
        let session = test_session(repo.clone());
        let session_ref = store.save_review(&session).unwrap();
        crate::persistence::storage::mark_session_active_in_dir(
            &session,
            session_ref.path(),
            &reviews_dir,
        )
        .unwrap();
        let slug = store.list_sessions_for_repo(&repo).unwrap()[0].slug.clone();

        let err =
            remove_session_with_store(&store, &slug, &repo, false, &mut Vec::new()).unwrap_err();

        assert!(matches!(err, TuicrError::InvalidInput(_)));
        assert!(err.to_string().contains("close its TUI before deleting it"));
        assert!(session_ref.path().exists());
    }

    #[test]
    fn should_error_when_named_session_does_not_exist() {
        let temp = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        let missing = temp.path().join("missing.json");

        let err = remove_session_with_store(
            &store,
            &missing.display().to_string(),
            Path::new("."),
            false,
            &mut Vec::new(),
        )
        .unwrap_err();

        assert!(matches!(err, TuicrError::InvalidInput(_)));
    }

    #[test]
    fn should_reject_pruning_when_age_exceeds_calendar_range() {
        let temp = tempdir().unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        let age = humantime::parse_duration("1000000000d").unwrap();
        assert!(chrono::Duration::from_std(age).is_ok());

        let err = prune_sessions_with_store(
            &store,
            PruneOptions {
                empty: false,
                older_than: Some(age),
                repo: None,
                all: true,
                dry_run: true,
            },
            &mut Vec::new(),
        )
        .unwrap_err();

        assert!(matches!(err, TuicrError::InvalidInput(_)));
    }

    #[test]
    fn should_prune_empty_sessions_with_matching_dry_run_output() {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store = ReviewStore::with_reviews_dir(temp.path().join("reviews"));
        let empty_ref = store.save_review(&test_session(repo.clone())).unwrap();

        let mut commented = test_session(repo.clone());
        commented.base_commit = "commented".to_string();
        commented.review_comments.push(Comment::new(
            "keep me".to_string(),
            CommentType::from_id("note"),
            None,
        ));
        let commented_ref = store.save_review(&commented).unwrap();

        let mut preview = Vec::new();
        prune_sessions_with_store(
            &store,
            PruneOptions {
                empty: true,
                older_than: None,
                repo: Some(&repo),
                all: false,
                dry_run: true,
            },
            &mut preview,
        )
        .unwrap();
        assert!(empty_ref.path().exists());
        assert!(commented_ref.path().exists());

        let mut removed = Vec::new();
        prune_sessions_with_store(
            &store,
            PruneOptions {
                empty: true,
                older_than: None,
                repo: Some(&repo),
                all: false,
                dry_run: false,
            },
            &mut removed,
        )
        .unwrap();

        let preview: serde_json::Value = serde_json::from_slice(&preview).unwrap();
        let removed: serde_json::Value = serde_json::from_slice(&removed).unwrap();
        assert_eq!(preview, removed);
        assert!(!empty_ref.path().exists());
        assert!(commented_ref.path().exists());
    }
}
