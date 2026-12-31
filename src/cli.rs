//! CLI argument parsing, backed by `clap`.
//!
//! The struct [`Cli`] is the clap-derived parser; [`CliArgs`] is the simple
//! POJO the rest of the binary consumes. Conversion lives in `From<Cli>`.

use std::path::PathBuf;
use std::time::Duration;

use clap::{ArgAction, ArgGroup, Args, Parser, Subcommand, ValueEnum};

use crate::theme::{AppearanceArg, ThemeArg};

/// CLI arguments consumed by the rest of the binary.
#[derive(Debug, Clone, Default)]
pub struct CliArgs {
    pub theme: Option<String>,
    pub appearance: Option<AppearanceArg>,
    /// Output to stdout instead of clipboard when exporting.
    pub output_to_stdout: bool,
    /// Skip checking for updates on startup.
    pub no_update_check: bool,
    /// Commit/revision range to review.
    pub revisions: Option<String>,
    /// Skip commit selector and review uncommitted changes directly.
    pub working_tree: bool,
    /// Filter diff to a specific file or directory path.
    pub path_filter: Option<String>,
    /// Open a file or directory, or include draft files in a Git revision review.
    pub file_paths: Vec<String>,
    /// Whole-repo annotation mode.
    pub all_files: bool,
    pub stdin: bool,
    /// Source line (new side) to put the cursor on at startup.
    pub start_line: Option<u32>,
    /// Direct PR target from `tuicr pr <target>`.
    pub pr_target: Option<String>,
    /// `tuicr pr` without a target: review the PR for the current branch.
    pub pr_current_branch: bool,
    /// Override the forge repo used for PR operations.
    pub repo_url: Option<String>,
    /// Use a named VCS remote for PR operations.
    pub remote: Option<String>,
    /// Non-interactive review session operation.
    pub review_command: Option<ReviewCommand>,
    /// Non-interactive agent skill operation.
    pub skill_command: Option<SkillCommand>,
    /// Update the installed tuicr binary and exit.
    pub update_command: bool,
    /// Exact version requested by `tuicr update`, if any.
    pub update_version: Option<semver::Version>,
}

#[derive(Parser, Debug)]
#[command(
    name = "tuicr",
    version,
    about = "A code review TUI with vim keybindings. Submit to GitHub, GitLab, Gitea/Forgejo, Bitbucket, Azure DevOps, or Gerrit, or export to the clipboard.",
    after_help = "Press ? in the application for keybinding help.",
    disable_help_subcommand = true
)]
struct Cli {
    #[command(flatten)]
    tui_options: TuiOptions,

    #[command(subcommand)]
    command: Option<Subcmd>,
}

/// Options that launch or configure the interactive TUI.
#[derive(Args, Debug, Clone, Default)]
struct TuiOptions {
    /// Commit range / revset to review (syntax depends on VCS backend).
    #[arg(
        short = 'r',
        long = "revisions",
        value_name = "REVSET",
        allow_hyphen_values = true
    )]
    revisions: Option<String>,

    /// Color theme to use. Bundled themes resolve first; local themes are
    /// loaded from the config `themes/` directory.
    #[arg(long, value_name = "THEME", value_parser = non_empty_theme_name)]
    theme: Option<String>,

    /// Appearance mode (light/dark/system); used when no explicit theme is set.
    #[arg(long, value_name = "MODE", value_parser = parse_appearance_arg)]
    appearance: Option<AppearanceArg>,

    /// Filter diff to a specific file or directory.
    #[arg(
        short = 'p',
        long = "path",
        value_name = "PATH",
        value_parser = non_empty_path,
        conflicts_with_all = ["file_paths", "all_files"],
    )]
    path_filter: Option<String>,

    /// Include uncommitted changes (skip commit selector when used alone;
    /// combine with commits when used with -r).
    #[arg(
        short = 'w',
        long = "working-tree",
        action = ArgAction::SetTrue,
        conflicts_with_all = ["file_paths", "all_files"],
    )]
    working_tree: bool,

    /// Annotate a file or directory. With a Git -r range, add untracked files (repeatable).
    #[arg(
        long = "file",
        value_name = "PATH",
        value_parser = non_empty_path,
        conflicts_with_all = ["path_filter", "working_tree", "all_files"],
    )]
    file_paths: Vec<String>,

    /// Start with the cursor on this line of the file (new side). Requires
    /// --file or --path; with several files, applies to the first.
    #[arg(long = "line", value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    start_line: Option<u32>,

    /// Review every tracked file in the cwd's git repo.
    #[arg(
        short = 'A',
        long = "all-files",
        action = ArgAction::SetTrue,
        conflicts_with_all = ["path_filter", "revisions", "working_tree", "file_paths"],
    )]
    all_files: bool,

    /// Read a unified diff from stdin (for use as `pager.diff`).
    #[arg(
        long = "stdin",
        action = ArgAction::SetTrue,
        conflicts_with_all = ["path_filter", "revisions", "working_tree", "file_paths", "all_files"],
    )]
    stdin: bool,

    /// Output to stdout instead of clipboard when exporting.
    #[arg(long = "stdout", action = ArgAction::SetTrue)]
    stdout: bool,

    /// Skip checking for updates on startup.
    #[arg(long = "no-update-check", action = ArgAction::SetTrue)]
    no_update_check: bool,

    /// Override the forge repo for PR operations. Accepts GitHub, GitLab,
    /// Gitea/Forgejo, Bitbucket, Azure DevOps, or Gerrit URLs (HTTPS, SCP-style SSH,
    /// or ssh:// forms).
    #[arg(
        long = "repo-url",
        value_name = "URL",
        value_parser = parse_repo_url
    )]
    repo_url: Option<String>,

    /// Use a named remote's fetch URL for PR operations (Git only).
    #[arg(
        long,
        value_name = "NAME",
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
        conflicts_with = "repo_url"
    )]
    remote: Option<String>,
}

#[derive(Subcommand, Debug)]
enum Subcmd {
    /// Open the interactive TUI.
    Tui(TuiCommand),
    /// Review a pull request, merge request, or Gerrit change.
    #[command(visible_alias = "mr")]
    Pr(PrCommand),
    /// Inspect or update persisted review sessions.
    Review {
        #[command(subcommand)]
        command: ReviewCommand,
    },
    /// Manage the bundled tuicr agent skill.
    Skill {
        #[command(subcommand)]
        command: SkillCommand,
    },
    /// Update the installed tuicr binary.
    Update {
        /// Install a specific SemVer release, including an older known-good version.
        #[arg(value_name = "VERSION")]
        version: Option<semver::Version>,
    },
}

/// Explicit `tuicr tui` entrypoint. With no nested command, opens the local
/// target selector / local diff TUI. `tuicr tui pr <target>` opens PR mode.
#[derive(Args, Debug, Clone, Default)]
struct TuiCommand {
    #[command(flatten)]
    options: TuiOptions,

    #[command(subcommand)]
    command: Option<TuiSubcmd>,
}

#[derive(Subcommand, Debug, Clone)]
enum TuiSubcmd {
    /// Review a pull request, merge request, or Gerrit change in the TUI.
    #[command(visible_alias = "mr")]
    Pr(PrCommand),
}

#[derive(Args, Debug, Clone, Default)]
struct PrCommand {
    /// PR target: <number>, <owner/repo#N>, or a PR URL. Defaults to the PR
    /// for the current branch.
    target: Option<String>,

    #[command(flatten)]
    options: TuiOptions,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum SkillCommand {
    /// Write the bundled SKILL.md and scripts to a directory.
    Export {
        /// Exact destination directory, created if missing.
        dir: PathBuf,
        /// Replace existing regular files belonging to the skill.
        #[arg(long)]
        force: bool,
    },
}

/// Non-interactive review session commands.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum ReviewCommand {
    /// List persisted review sessions for a checkout or forge repo.
    List {
        /// Repo selector: a checkout path, or a forge coordinate like
        /// `owner/repo`, `host/owner/repo`, or a repo/PR URL. A path also
        /// surfaces PR sessions for that checkout's origin repo.
        #[arg(long, value_name = "PATH|OWNER/REPO", default_value = ".")]
        repo: PathBuf,

        /// List every persisted session (local and PR), ignoring --repo.
        #[arg(long)]
        all: bool,
    },

    /// Add a local draft comment to a persisted session.
    Add {
        /// Session slug from `tuicr review list` (local or PR), or path to a
        /// session JSON file.
        #[arg(long, value_name = "SESSION")]
        session: String,

        /// JSON payload. Use literal JSON, @path/to/file.json, or - for stdin.
        #[arg(long, value_name = "JSON|@FILE|-")]
        input: Option<String>,

        /// Repo selector used to resolve a local session slug (path or
        /// `owner/repo`). PR slugs and JSON paths resolve without it.
        #[arg(long, value_name = "PATH|OWNER/REPO", default_value = ".")]
        repo: PathBuf,

        /// Comment classification. Defaults to `none` (no type, no `[TYPE]`
        /// prefix); pass a type configured via `comment_types` to classify.
        /// An id absent from a configured `comment_types` warns on stderr but
        /// is still stored.
        #[arg(long = "type", value_name = "TYPE", default_value = "none", value_parser = non_empty_comment_type)]
        comment_type: String,

        /// File path for a file, line, or range comment. Omit for a review comment.
        #[arg(long = "target-file", value_name = "PATH")]
        file: Option<PathBuf>,

        /// Line number for a line or range comment. Requires --target-file.
        #[arg(long, value_name = "LINE", requires = "file")]
        line: Option<u32>,

        /// End line for a range comment. Requires --line.
        #[arg(long = "end-line", value_name = "LINE", requires = "line")]
        end_line: Option<u32>,

        /// Diff side for line and range comments.
        #[arg(long, value_enum, default_value_t = LineSideArg::New)]
        side: LineSideArg,

        /// Author stamped on the new comment. Pass an explicit value when
        /// invoking from an agent (e.g. `--username "Claude Opus 4.7"`) so
        /// human and agent comments are visually distinguished in the TUI.
        /// Falls back to the config `username` setting, then to `"user"`.
        #[arg(long, value_name = "NAME")]
        username: Option<String>,

        /// Comment text.
        #[arg(
            value_name = "COMMENT",
            required_unless_present = "input",
            value_parser = non_empty_comment_text,
            allow_hyphen_values = true
        )]
        content: Option<String>,
    },

    /// Print comments stored in a persisted session.
    #[command(alias = "get")]
    Comments {
        /// Session slug from `tuicr review list` (local or PR), or path to a
        /// session JSON file.
        #[arg(long, value_name = "SESSION")]
        session: String,

        /// Repo selector used to resolve a local session slug (path or
        /// `owner/repo`). PR slugs and JSON paths resolve without it.
        #[arg(long, value_name = "PATH|OWNER/REPO", default_value = ".")]
        repo: PathBuf,
    },

    /// Delete one local draft comment from a persisted session.
    Delete {
        /// Session slug from `tuicr review list` (local or PR), or path to a
        /// session JSON file.
        #[arg(long, value_name = "SESSION")]
        session: String,

        /// Id of the comment to delete, as reported by `tuicr review comments`.
        #[arg(long = "comment-id", value_name = "ID")]
        comment_id: String,

        /// Repo selector used to resolve a local session slug (path or
        /// `owner/repo`). PR slugs and JSON paths resolve without it.
        #[arg(long, value_name = "PATH|OWNER/REPO", default_value = ".")]
        repo: PathBuf,
    },

    /// Clear all comments in a persisted session, keeping review marks.
    Clearc {
        /// Session slug from `tuicr review list` (local or PR), or path to a
        /// session JSON file.
        #[arg(long, value_name = "SESSION")]
        session: String,

        /// Repo selector used to resolve a local session slug (path or
        /// `owner/repo`). PR slugs and JSON paths resolve without it.
        #[arg(long, value_name = "PATH|OWNER/REPO", default_value = ".")]
        repo: PathBuf,
    },

    /// Clear all comments and review marks in a persisted session.
    Clear {
        /// Session slug from `tuicr review list` (local or PR), or path to a
        /// session JSON file.
        #[arg(long, value_name = "SESSION")]
        session: String,

        /// Repo selector used to resolve a local session slug (path or
        /// `owner/repo`). PR slugs and JSON paths resolve without it.
        #[arg(long, value_name = "PATH|OWNER/REPO", default_value = ".")]
        repo: PathBuf,
    },

    /// Delete one persisted review session.
    #[command(
        alias = "remove",
        long_about = "Delete one persisted review session. Active sessions are rejected; close their TUI before deleting them."
    )]
    Rm {
        /// Session slug from `tuicr review list` (local or PR), or path to a
        /// session JSON file.
        #[arg(long, value_name = "SESSION")]
        session: String,

        /// Context for resolving a local session slug. Ignored for PR slugs
        /// and JSON paths.
        #[arg(long, value_name = "PATH|OWNER/REPO", default_value = ".")]
        repo: PathBuf,

        /// Delete only if the session has no comments or reviewed files/hunks.
        #[arg(long)]
        empty: bool,
    },

    /// Delete persisted sessions that match an age or emptiness criterion.
    #[command(
        long_about = "Delete persisted sessions matching exactly one criterion. Active sessions are skipped, including in dry runs.",
        group(
            ArgGroup::new("criterion")
                .required(true)
                .multiple(false)
                .args(["empty", "older_than"])
        ),
        group(
            ArgGroup::new("scope")
                .multiple(false)
                .args(["repo", "all"])
        )
    )]
    Prune {
        /// Select sessions with no comments or reviewed files/hunks.
        #[arg(long)]
        empty: bool,

        /// Select sessions last updated more than DURATION ago.
        #[arg(
            long,
            value_name = "DURATION",
            value_parser = humantime::parse_duration
        )]
        older_than: Option<Duration>,

        /// Limit pruning to sessions for PATH|OWNER/REPO. Defaults to the
        /// current directory; cannot be combined with --all. Shorthand must
        /// identify one repository; ambiguous selectors are rejected.
        #[arg(long, value_name = "PATH|OWNER/REPO")]
        repo: Option<PathBuf>,

        /// Prune sessions across all repositories instead of using --repo.
        #[arg(long)]
        all: bool,

        /// Print matching sessions without deleting them.
        #[arg(long)]
        dry_run: bool,
    },
}

/// Diff side accepted by `tuicr review add --side`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineSideArg {
    Old,
    #[default]
    New,
}

impl From<Cli> for CliArgs {
    fn from(cli: Cli) -> Self {
        let (options, pr) = match cli.command {
            Some(Subcmd::Tui(command)) => match command.command {
                Some(TuiSubcmd::Pr(pr)) => (
                    cli.tui_options.merge(command.options).merge(pr.options),
                    Some(pr.target),
                ),
                None => (cli.tui_options.merge(command.options), None),
            },
            Some(Subcmd::Pr(pr)) => (cli.tui_options.merge(pr.options), Some(pr.target)),
            Some(Subcmd::Review { command }) => {
                return Self {
                    review_command: Some(command),
                    ..Self::default()
                };
            }
            Some(Subcmd::Skill { command }) => {
                return Self {
                    skill_command: Some(command),
                    ..Self::default()
                };
            }
            Some(Subcmd::Update { version }) => {
                return Self {
                    update_command: true,
                    update_version: version,
                    ..Self::default()
                };
            }
            None => (cli.tui_options, None),
        };
        Self {
            theme: options.theme,
            appearance: options.appearance,
            output_to_stdout: options.stdout,
            no_update_check: options.no_update_check,
            revisions: options.revisions,
            working_tree: options.working_tree,
            path_filter: options.path_filter,
            file_paths: options.file_paths,
            all_files: options.all_files,
            stdin: options.stdin,
            start_line: options.start_line,
            pr_current_branch: matches!(pr, Some(None)),
            pr_target: pr.flatten(),
            repo_url: options.repo_url,
            remote: options.remote,
            ..Self::default()
        }
    }
}

impl TuiOptions {
    fn has_any_explicit_value(&self) -> bool {
        self.theme.is_some()
            || self.appearance.is_some()
            || self.stdout
            || self.no_update_check
            || self.revisions.is_some()
            || self.working_tree
            || self.path_filter.is_some()
            || !self.file_paths.is_empty()
            || self.start_line.is_some()
            || self.all_files
            || self.stdin
            || self.repo_url.is_some()
            || self.remote.is_some()
    }

    fn merge(mut self, later: TuiOptions) -> Self {
        let revisions = later.revisions.or(self.revisions);
        let file_paths = if revisions.is_some() {
            self.file_paths.extend(later.file_paths);
            self.file_paths
        } else if later.file_paths.is_empty() {
            self.file_paths
        } else {
            later.file_paths
        };
        Self {
            theme: later.theme.or(self.theme),
            appearance: later.appearance.or(self.appearance),
            stdout: self.stdout || later.stdout,
            no_update_check: self.no_update_check || later.no_update_check,
            revisions,
            working_tree: self.working_tree || later.working_tree,
            path_filter: later.path_filter.or(self.path_filter),
            file_paths,
            start_line: later.start_line.or(self.start_line),
            all_files: self.all_files || later.all_files,
            stdin: self.stdin || later.stdin,
            repo_url: later.repo_url.or(self.repo_url),
            remote: later.remote.or(self.remote),
        }
    }
}

impl Cli {
    fn try_into_args(self) -> std::result::Result<CliArgs, clap::Error> {
        match (
            self.tui_options.has_any_explicit_value(),
            self.non_tui_command_name(),
        ) {
            (true, Some(command_name)) => Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                format!(
                    "TUI options cannot be used with `tuicr {command_name}`; run `tuicr {command_name} --help` for command options\n"
                ),
            )),
            _ => {
                let args: CliArgs = self.into();
                let pr_mode = args.pr_target.is_some() || args.pr_current_branch;
                if args.start_line.is_some() && pr_mode {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--line cannot be used with `tuicr pr`\n",
                    ));
                }
                if pr_mode {
                    for (flag, given) in [
                        ("--revisions", args.revisions.is_some()),
                        ("--working-tree", args.working_tree),
                        ("--path", args.path_filter.is_some()),
                        ("--file", !args.file_paths.is_empty()),
                        ("--all-files", args.all_files),
                        ("--stdin", args.stdin),
                    ] {
                        if given {
                            return Err(clap::Error::raw(
                                clap::error::ErrorKind::ArgumentConflict,
                                format!("{flag} cannot be used with `tuicr pr`\n"),
                            ));
                        }
                    }
                }
                // clap only checks conflicts within one command level, and
                // the root, `tui` and `pr` levels are merged afterwards.
                let has_files = !args.file_paths.is_empty();
                let has_other_scope = args.working_tree || args.path_filter.is_some();
                if args.stdin
                    && (args.revisions.is_some() || has_other_scope || has_files || args.all_files)
                {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--file, --all-files, --stdin and the diff scope flags (--revisions, --working-tree, --path) cannot be combined\n",
                    ));
                }
                if args.all_files && (args.revisions.is_some() || has_other_scope || has_files)
                    || has_files && has_other_scope
                {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        "These review scope flags cannot be combined. Use --all-files on its own or pair --file with --revisions\n",
                    ));
                }
                if args.file_paths.len() > 1 && args.revisions.is_none() {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        "Repeated --file requires --revisions\n",
                    ));
                }
                if args.start_line.is_some() && !has_files && args.path_filter.is_none() {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::MissingRequiredArgument,
                        "--line requires --file or --path\n",
                    ));
                }
                if args.remote.is_some() && args.repo_url.is_some() {
                    return Err(clap::Error::raw(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--remote cannot be used with --repo-url\n",
                    ));
                }
                Ok(args)
            }
        }
    }

    fn non_tui_command_name(&self) -> Option<&'static str> {
        match self.command {
            Some(Subcmd::Review { .. }) => Some("review"),
            Some(Subcmd::Skill { .. }) => Some("skill"),
            Some(Subcmd::Update { .. }) => Some("update"),
            _ => None,
        }
    }
}

fn parse_appearance_arg(s: &str) -> Result<AppearanceArg, String> {
    AppearanceArg::parse_name(s).ok_or_else(|| {
        let valid = AppearanceArg::valid_values_display();
        format!("Unknown appearance '{s}'. Valid options: {valid}")
    })
}

fn non_empty_theme_name(s: &str) -> Result<String, String> {
    if s.is_empty() {
        let valid = ThemeArg::valid_values_display();
        Err(format!("--theme requires a value ({valid})"))
    } else {
        Ok(s.to_string())
    }
}

/// Reject `--repo-url` values that don't parse as a supported forge remote URL
/// (GitHub, GitLab, Gitea/Forgejo, Bitbucket, Azure DevOps, or Gerrit) so the failure is
/// surfaced at startup rather than when the PR tab is opened.
fn parse_repo_url(s: &str) -> Result<String, String> {
    if crate::forge::parse_any_remote_url(s).is_some() {
        Ok(s.to_string())
    } else {
        Err(format!(
            "--repo-url value '{s}' is not a recognized GitHub, GitLab, Gitea/Forgejo, Bitbucket, \
             Azure DevOps, or Gerrit URL. Expected forms like: https://github.com/owner/repo, \
             git@gitlab.com:owner/repo, https://gitea.com/owner/repo, \
             https://bitbucket.org/workspace/repo, \
             https://dev.azure.com/org/project/_git/repo, or \
             https://gerrit.example.com/my/project"
        ))
    }
}

fn non_empty_path(s: &str) -> Result<String, String> {
    if s.is_empty() {
        Err("a file or directory path is required".to_string())
    } else {
        Ok(s.to_string())
    }
}

fn non_empty_comment_type(s: &str) -> Result<String, String> {
    if s.is_empty() {
        Err("a comment type is required".to_string())
    } else {
        Ok(s.to_string())
    }
}

fn non_empty_comment_text(s: &str) -> Result<String, String> {
    if s.trim().is_empty() {
        Err("comment text cannot be empty".to_string())
    } else {
        Ok(s.to_string())
    }
}

/// Parse CLI arguments from `std::env::args`. On `--help`/`--version`/parse
/// errors, clap prints to stdout/stderr and exits the process.
pub fn parse_cli_args() -> CliArgs {
    match Cli::parse().try_into_args() {
        Ok(args) => args,
        Err(err) => err.exit(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    fn parse_for_test(args: &[&str]) -> Result<CliArgs, clap::Error> {
        Cli::try_parse_from(args).and_then(Cli::try_into_args)
    }

    #[test]
    fn merged_option_conflicts_end_with_a_newline() {
        for args in [
            [
                "tuicr",
                "--remote",
                "a",
                "tui",
                "--repo-url",
                "https://github.com/o/r",
            ]
            .as_slice(),
            ["tuicr", "--theme", "dark", "review", "list"].as_slice(),
        ] {
            let error = parse_for_test(args).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
            assert!(error.to_string().ends_with('\n'), "{error}");
        }
    }

    #[test]
    fn help_text_names_every_supported_forge() {
        use clap::CommandFactory;
        let cmd = Cli::command();
        let root_about = cmd.get_about().expect("root about").to_string();
        let pr = cmd.find_subcommand("pr").expect("pr subcommand");
        let pr_about = pr.get_about().expect("pr about").to_string();
        let repo_url_help = pr
            .get_arguments()
            .find(|arg| arg.get_long() == Some("repo-url"))
            .and_then(|arg| arg.get_help())
            .expect("pr --repo-url help")
            .to_string();
        for forge in [
            "GitHub",
            "GitLab",
            "Gitea",
            "Forgejo",
            "Bitbucket",
            "Azure DevOps",
            "Gerrit",
        ] {
            assert!(
                root_about.contains(forge),
                "root about omits {forge}: {root_about}"
            );
            assert!(
                repo_url_help.contains(forge),
                "pr --repo-url help omits {forge}: {repo_url_help}"
            );
        }
        // The pr summary names review kinds rather than forges; it must not
        // regress to a GitHub/GitLab-only description.
        assert!(
            !pr_about.contains("GitHub") && pr_about.contains("Gerrit"),
            "pr about is forge-specific: {pr_about}"
        );
    }

    #[test]
    fn should_parse_line_with_file() {
        let parsed = parse_for_test(&["tuicr", "--file", "README.md", "--line", "42"])
            .expect("parse should succeed");
        assert_eq!(parsed.file_paths, ["README.md"]);
        assert_eq!(parsed.start_line, Some(42));
    }

    #[test]
    fn should_collect_revision_drafts_across_command_levels() {
        let parsed = parse_for_test(&[
            "tuicr",
            "--file",
            ".drafts/description.md",
            "tui",
            "-r",
            "main..HEAD",
            "--file",
            "notes.md",
            "--file",
            "checklist.md",
        ])
        .expect("revision review accepts multiple draft paths");
        assert_eq!(parsed.revisions.as_deref(), Some("main..HEAD"));
        assert_eq!(
            parsed.file_paths,
            [".drafts/description.md", "notes.md", "checklist.md"]
        );
    }

    #[test]
    fn should_preserve_standalone_file_option_across_command_levels() {
        let parsed = parse_for_test(&["tuicr", "--file", "first.md", "tui", "--file", "second.md"])
            .expect("the later standalone file wins");
        assert_eq!(parsed.file_paths, ["second.md"]);

        let err = parse_for_test(&["tuicr", "--file", "one.md", "--file", "two.md"])
            .expect_err("repeatable files require a revision");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_parse_line_with_path_filter() {
        let parsed = parse_for_test(&["tuicr", "-w", "-p", "src/cli.rs", "--line", "7"])
            .expect("parse should succeed");
        assert_eq!(parsed.path_filter.as_deref(), Some("src/cli.rs"));
        assert_eq!(parsed.start_line, Some(7));
    }

    #[test]
    fn should_parse_line_after_tui_subcommand() {
        let parsed = parse_for_test(&["tuicr", "tui", "--file", "a.md", "--line", "3"])
            .expect("parse should succeed");
        assert_eq!(parsed.start_line, Some(3));
    }

    #[test]
    fn should_reject_line_without_file_or_path() {
        let err = parse_for_test(&["tuicr", "--line", "42"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument);
        assert!(err.to_string().contains("--line requires --file or --path"));
    }

    #[test]
    fn should_reject_line_with_pr_subcommand() {
        for args in [
            &["tuicr", "pr", "125", "-p", "src/cli.rs", "--line", "3"][..],
            &[
                "tuicr",
                "tui",
                "pr",
                "125",
                "-p",
                "src/cli.rs",
                "--line",
                "3",
            ][..],
        ] {
            let err = parse_for_test(args).expect_err("parse should fail");
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
            assert!(
                err.to_string()
                    .contains("--line cannot be used with `tuicr pr`")
            );
        }
    }

    #[test]
    fn should_reject_conflicting_flags_split_across_levels() {
        for args in [
            &["tuicr", "-A", "tui", "--file", "f.md"][..],
            &["tuicr", "--file", "f.md", "tui", "--path", "src/"][..],
            &["tuicr", "-r", "HEAD", "tui", "-A"][..],
            &["tuicr", "-w", "tui", "--file", "f.md"][..],
        ] {
            let err = parse_for_test(args).expect_err("parse should fail");
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict, "{args:?}");
        }
    }

    #[test]
    fn should_reject_local_only_flags_with_pr_subcommand() {
        for args in [
            &["tuicr", "pr", "125", "--file", "f.md"][..],
            &["tuicr", "pr", "125", "-A"][..],
            &["tuicr", "pr", "125", "-p", "src/"][..],
            &["tuicr", "pr", "125", "-r", "HEAD~2..HEAD", "-w"][..],
            &["tuicr", "-w", "pr", "125"][..],
        ] {
            let err = parse_for_test(args).expect_err("parse should fail");
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict, "{args:?}");
        }
    }

    #[test]
    fn should_allow_revisions_with_working_tree() {
        let parsed =
            parse_for_test(&["tuicr", "-r", "HEAD~2..HEAD", "tui", "-w"]).expect("should parse");
        assert!(parsed.working_tree);
    }

    #[test]
    fn should_let_a_later_line_override_an_earlier_one() {
        let parsed = parse_for_test(&[
            "tuicr", "--line", "3", "tui", "--file", "a.md", "--line", "9",
        ])
        .expect("parse should succeed");
        assert_eq!(parsed.start_line, Some(9));
    }

    #[test]
    fn should_reject_line_zero() {
        let err = parse_for_test(&["tuicr", "--file", "a.md", "--line", "0"])
            .expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn should_reject_line_with_review_command() {
        let err = parse_for_test(&["tuicr", "--line", "3", "review", "list"])
            .expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_parse_theme_when_provided() {
        let parsed = parse_for_test(&["tuicr", "--theme", "light"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("light".to_string()));
    }

    #[test]
    fn should_parse_catppuccin_themes() {
        let parsed = parse_for_test(&["tuicr", "--theme", "catppuccin-mocha"])
            .expect("parse should succeed");
        assert_eq!(parsed.theme, Some("catppuccin-mocha".to_string()));

        let parsed =
            parse_for_test(&["tuicr", "--theme=catppuccin-latte"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("catppuccin-latte".to_string()));
    }

    #[test]
    fn should_parse_ayu_light_theme() {
        let parsed =
            parse_for_test(&["tuicr", "--theme", "ayu-light"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("ayu-light".to_string()));
    }

    #[test]
    fn should_parse_onedark_theme() {
        let parsed =
            parse_for_test(&["tuicr", "--theme", "onedark"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("onedark".to_string()));
    }

    #[test]
    fn should_parse_gruvbox_themes() {
        let parsed =
            parse_for_test(&["tuicr", "--theme", "gruvbox-dark"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("gruvbox-dark".to_string()));

        let parsed =
            parse_for_test(&["tuicr", "--theme=gruvbox-light"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("gruvbox-light".to_string()));
    }

    #[test]
    fn should_parse_everforest_themes() {
        let parsed =
            parse_for_test(&["tuicr", "--theme", "everforest-dark"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("everforest-dark".to_string()));

        let parsed =
            parse_for_test(&["tuicr", "--theme=everforest-light"]).expect("parse should succeed");
        assert_eq!(parsed.theme, Some("everforest-light".to_string()));
    }

    #[test]
    fn should_leave_theme_none_when_not_provided() {
        let parsed = parse_for_test(&["tuicr"]).expect("parse should succeed");
        assert_eq!(parsed.theme, None);
    }

    #[test]
    fn should_parse_working_tree_short_flag() {
        let parsed = parse_for_test(&["tuicr", "-w"]).expect("parse should succeed");
        assert!(parsed.working_tree);
    }

    #[test]
    fn should_parse_working_tree_long_flag() {
        let parsed = parse_for_test(&["tuicr", "--working-tree"]).expect("parse should succeed");
        assert!(parsed.working_tree);
    }

    #[test]
    fn should_default_working_tree_to_false() {
        let parsed = parse_for_test(&["tuicr"]).expect("parse should succeed");
        assert!(!parsed.working_tree);
    }

    #[test]
    fn should_parse_working_tree_with_revisions() {
        let parsed =
            parse_for_test(&["tuicr", "-w", "-r", "HEAD~3..HEAD"]).expect("parse should succeed");
        assert!(parsed.working_tree);
        assert_eq!(parsed.revisions, Some("HEAD~3..HEAD".to_string()));
    }

    #[test]
    fn should_allow_custom_theme_name_in_separate_arg() {
        let parsed = parse_for_test(&["tuicr", "--theme", "tuicr-teal"])
            .expect("custom theme parse should succeed");
        assert_eq!(parsed.theme, Some("tuicr-teal".to_string()));
    }

    #[test]
    fn should_allow_custom_theme_name_in_equals_arg() {
        let parsed = parse_for_test(&["tuicr", "--theme=tuicr-teal"])
            .expect("custom theme parse should succeed");
        assert_eq!(parsed.theme, Some("tuicr-teal".to_string()));
    }

    #[test]
    fn should_error_when_theme_value_missing() {
        let err = parse_for_test(&["tuicr", "--theme"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::InvalidValue);
    }

    #[test]
    fn should_parse_appearance_when_provided() {
        let parsed =
            parse_for_test(&["tuicr", "--appearance", "system"]).expect("parse should succeed");
        assert_eq!(parsed.appearance, Some(AppearanceArg::System));
    }

    #[test]
    fn should_error_for_invalid_appearance() {
        let err =
            parse_for_test(&["tuicr", "--appearance", "nope"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ValueValidation);
        assert!(err.to_string().contains("Unknown appearance 'nope'"));
    }

    #[test]
    fn should_parse_path_short_flag() {
        let parsed = parse_for_test(&["tuicr", "-p", "src/main.rs"]).expect("parse should succeed");
        assert_eq!(parsed.path_filter, Some("src/main.rs".to_string()));
    }

    #[test]
    fn should_parse_path_long_flag() {
        let parsed = parse_for_test(&["tuicr", "--path", "src/"]).expect("parse should succeed");
        assert_eq!(parsed.path_filter, Some("src/".to_string()));
    }

    #[test]
    fn should_parse_path_equals_syntax() {
        let parsed = parse_for_test(&["tuicr", "--path=plans/current-plan.md"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.path_filter,
            Some("plans/current-plan.md".to_string())
        );
    }

    #[test]
    fn should_error_when_path_value_missing() {
        let err = parse_for_test(&["tuicr", "--path"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::InvalidValue);
    }

    #[test]
    fn should_error_when_path_equals_empty() {
        let err = parse_for_test(&["tuicr", "--path="]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn should_default_path_filter_to_none() {
        let parsed = parse_for_test(&["tuicr"]).expect("parse should succeed");
        assert_eq!(parsed.path_filter, None);
    }

    #[test]
    fn should_parse_path_with_working_tree() {
        let parsed =
            parse_for_test(&["tuicr", "-p", "file.md", "-w"]).expect("parse should succeed");
        assert_eq!(parsed.path_filter, Some("file.md".to_string()));
        assert!(parsed.working_tree);
    }

    #[test]
    fn should_parse_path_with_revisions() {
        let parsed = parse_for_test(&["tuicr", "--path", "src/", "-r", "HEAD~3.."])
            .expect("parse should succeed");
        assert_eq!(parsed.path_filter, Some("src/".to_string()));
        assert_eq!(parsed.revisions, Some("HEAD~3..".to_string()));
    }

    #[test]
    fn should_reject_file_combined_with_path() {
        let err = parse_for_test(&["tuicr", "--file", "f.md", "--path", "src/"])
            .expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_allow_file_combined_with_revisions() {
        let parsed = parse_for_test(&["tuicr", "--file", "f.md", "-r", "HEAD~1.."])
            .expect("revision review accepts a draft");
        assert_eq!(parsed.file_paths, ["f.md"]);
        assert_eq!(parsed.revisions.as_deref(), Some("HEAD~1.."));
    }

    #[test]
    fn should_reject_file_combined_with_working_tree() {
        let err =
            parse_for_test(&["tuicr", "--file", "f.md", "-w"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_reject_all_files_combined_with_path() {
        let err =
            parse_for_test(&["tuicr", "-A", "--path", "src/"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_reject_all_files_combined_with_file() {
        let err =
            parse_for_test(&["tuicr", "-A", "--file", "f.md"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_parse_all_files_short_flag() {
        let parsed = parse_for_test(&["tuicr", "-A"]).expect("parse should succeed");
        assert!(parsed.all_files);
    }

    #[test]
    fn should_parse_all_files_long_flag() {
        let parsed = parse_for_test(&["tuicr", "--all-files"]).expect("parse should succeed");
        assert!(parsed.all_files);
    }

    #[test]
    fn should_parse_stdout_flag() {
        let parsed = parse_for_test(&["tuicr", "--stdout"]).expect("parse should succeed");
        assert!(parsed.output_to_stdout);
    }

    #[test]
    fn should_parse_no_update_check_flag() {
        let parsed = parse_for_test(&["tuicr", "--no-update-check"]).expect("parse should succeed");
        assert!(parsed.no_update_check);
    }

    #[test]
    fn should_parse_skill_export() {
        for force in [false, true] {
            let mut args = vec!["tuicr", "skill", "export", ".agents/skills/tuicr"];
            if force {
                args.push("--force");
            }
            assert_eq!(
                parse_for_test(&args).unwrap().skill_command,
                Some(SkillCommand::Export {
                    dir: PathBuf::from(".agents/skills/tuicr"),
                    force,
                })
            );
        }
    }

    #[test]
    fn should_require_skill_export_directory() {
        let err = parse_for_test(&["tuicr", "skill", "export"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn should_parse_update_command_without_tui_options() {
        let parsed = parse_for_test(&["tuicr", "update"]).expect("parse should succeed");
        assert!(parsed.update_command);
        assert_eq!(parsed.update_version, None);
        assert_eq!(parsed.review_command, None);
    }

    #[test]
    fn should_parse_specific_update_version() {
        let parsed = parse_for_test(&["tuicr", "update", "0.18.0"]).expect("parse should succeed");
        assert!(parsed.update_command);
        assert_eq!(
            parsed.update_version.as_ref().map(ToString::to_string),
            Some("0.18.0".to_string())
        );
    }

    #[test]
    fn should_reject_invalid_update_version() {
        let err = parse_for_test(&["tuicr", "update", "latest"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn should_reject_tui_options_with_update_command() {
        let err =
            parse_for_test(&["tuicr", "--theme", "dark", "update"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_parse_pr_target_as_bare_number() {
        let parsed = parse_for_test(&["tuicr", "pr", "125"]).expect("parse should succeed");
        assert_eq!(parsed.pr_target, Some("125".to_string()));
    }

    #[test]
    fn should_parse_mr_alias_like_pr() {
        let parsed = parse_for_test(&["tuicr", "mr", "125"]).expect("parse should succeed");
        assert_eq!(parsed.pr_target, Some("125".to_string()));
    }

    #[test]
    fn should_parse_tui_mr_alias_like_pr() {
        let parsed = parse_for_test(&["tuicr", "tui", "mr", "125"]).expect("parse should succeed");
        assert_eq!(parsed.pr_target, Some("125".to_string()));
    }

    #[test]
    fn should_parse_pr_target_as_owner_repo_hash() {
        let parsed =
            parse_for_test(&["tuicr", "pr", "agavra/tuicr#125"]).expect("parse should succeed");
        assert_eq!(parsed.pr_target, Some("agavra/tuicr#125".to_string()));
    }

    #[test]
    fn should_parse_pr_target_as_full_url() {
        let parsed = parse_for_test(&["tuicr", "pr", "https://github.com/agavra/tuicr/pull/125"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.pr_target,
            Some("https://github.com/agavra/tuicr/pull/125".to_string()),
        );
    }

    #[test]
    fn should_use_current_branch_when_pr_target_is_missing() {
        for argv in [
            &["tuicr", "pr"][..],
            &["tuicr", "mr"],
            &["tuicr", "tui", "pr"],
            &["tuicr", "pr", "--theme", "dark"],
        ] {
            let parsed = parse_for_test(argv).expect("parse should succeed");
            assert_eq!(parsed.pr_target, None, "{argv:?}");
            assert!(parsed.pr_current_branch, "{argv:?}");
        }
    }

    #[test]
    fn should_not_use_current_branch_when_pr_target_is_given() {
        let parsed = parse_for_test(&["tuicr", "pr", "125"]).expect("parse should succeed");
        assert!(!parsed.pr_current_branch);
        let parsed = parse_for_test(&["tuicr"]).expect("parse should succeed");
        assert!(!parsed.pr_current_branch);
    }

    #[test]
    fn should_reject_local_review_flags_with_current_branch_pr() {
        for flag in [&["-w"][..], &["-r", "HEAD~1"], &["--file", "a.rs"], &["-A"]] {
            let mut argv = vec!["tuicr", "pr"];
            argv.extend_from_slice(flag);
            let err = parse_for_test(&argv).expect_err("parse should fail");
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict, "{argv:?}");
        }
        let err = parse_for_test(&["tuicr", "pr", "--line", "3"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_combine_pr_target_with_theme_flag() {
        // Legacy `tuicr pr` still accepts TUI flags on the subcommand.
        let parsed = parse_for_test(&["tuicr", "pr", "125", "--theme", "dark"])
            .expect("parse should succeed");
        assert_eq!(parsed.pr_target, Some("125".to_string()));
        assert_eq!(parsed.theme, Some("dark".to_string()));
    }

    #[test]
    fn should_allow_root_tui_options_before_legacy_pr_subcommand() {
        let parsed = parse_for_test(&["tuicr", "--theme", "dark", "pr", "125"])
            .expect("parse should succeed");
        assert_eq!(parsed.pr_target, Some("125".to_string()));
        assert_eq!(parsed.theme, Some("dark".to_string()));
    }

    #[test]
    fn should_parse_explicit_tui_command() {
        let parsed = parse_for_test(&["tuicr", "tui", "-w", "--theme", "dark"])
            .expect("parse should succeed");
        assert!(parsed.working_tree);
        assert_eq!(parsed.theme, Some("dark".to_string()));
        assert_eq!(parsed.pr_target, None);
        assert_eq!(parsed.review_command, None);
    }

    #[test]
    fn should_parse_explicit_tui_pr_command() {
        let parsed = parse_for_test(&["tuicr", "tui", "pr", "125", "--theme", "dark"])
            .expect("parse should succeed");
        assert_eq!(parsed.pr_target, Some("125".to_string()));
        assert_eq!(parsed.theme, Some("dark".to_string()));
    }

    #[test]
    fn should_reject_root_tui_options_before_subcommands() {
        let err = parse_for_test(&["tuicr", "--theme", "dark", "review", "list"])
            .expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn should_leave_pr_target_none_when_no_pr_subcommand() {
        let parsed = parse_for_test(&["tuicr"]).expect("parse should succeed");
        assert_eq!(parsed.pr_target, None);
    }

    #[test]
    fn should_parse_repo_url_https() {
        let parsed = parse_for_test(&["tuicr", "--repo-url", "https://github.com/slatedb/slatedb"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.repo_url,
            Some("https://github.com/slatedb/slatedb".to_string())
        );
    }

    #[test]
    fn should_parse_repo_url_equals_form() {
        let parsed = parse_for_test(&["tuicr", "--repo-url=git@github.com:slatedb/slatedb.git"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.repo_url,
            Some("git@github.com:slatedb/slatedb.git".to_string())
        );
    }

    #[test]
    fn should_parse_repo_url_ssh_scheme() {
        let parsed = parse_for_test(&[
            "tuicr",
            "--repo-url",
            "ssh://git@github.com/slatedb/slatedb.git",
        ])
        .expect("parse should succeed");
        assert_eq!(
            parsed.repo_url,
            Some("ssh://git@github.com/slatedb/slatedb.git".to_string())
        );
    }

    #[test]
    fn should_error_when_repo_url_value_missing() {
        let err = parse_for_test(&["tuicr", "--repo-url"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::InvalidValue);
    }

    #[test]
    fn should_error_when_repo_url_unparseable() {
        let err =
            parse_for_test(&["tuicr", "--repo-url", "not-a-url"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ValueValidation);
        assert!(
            err.to_string()
                .contains("not a recognized GitHub, GitLab, Gitea/Forgejo, Bitbucket, Azure"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn should_accept_repo_url_for_every_supported_forge() {
        // `--repo-url` used to validate against GitHub only, which silently
        // rejected GitLab, Bitbucket, Azure DevOps, and Gerrit remotes.
        for url in [
            "https://github.com/slatedb/slatedb.git",
            "https://gitlab.com/owner/repo.git",
            "https://bitbucket.org/example-workspace/repo.git",
            "git@bitbucket.org:example-workspace/repo.git",
            "https://dev.azure.com/org/project/_git/repo",
            "https://gitea.com/owner/repo.git",
            "git@gitea.example.com:owner/repo.git",
            "https://gerrit.example.com/my/project",
            "ssh://reviewer@review.example.com:29418/my/project",
        ] {
            let parsed = parse_for_test(&["tuicr", "--repo-url", url])
                .unwrap_or_else(|err| panic!("{url} should parse: {err}"));
            assert_eq!(parsed.repo_url, Some(url.to_string()));
        }
    }

    #[test]
    fn should_error_when_repo_url_equals_empty() {
        let err = parse_for_test(&["tuicr", "--repo-url="]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn should_leave_repo_url_none_when_not_provided() {
        let parsed = parse_for_test(&["tuicr"]).expect("parse should succeed");
        assert_eq!(parsed.repo_url, None);
    }

    #[test]
    fn should_reject_conflicting_remote_and_repo_url_across_command_levels() {
        for args in [
            vec![
                "tuicr",
                "pr",
                "382",
                "--remote",
                "upstream",
                "--repo-url",
                "https://github.com/owner/repo",
            ],
            vec![
                "tuicr",
                "--remote",
                "upstream",
                "tui",
                "pr",
                "382",
                "--repo-url",
                "https://github.com/owner/repo",
            ],
            vec![
                "tuicr",
                "--repo-url",
                "https://github.com/owner/repo",
                "tui",
                "--remote",
                "upstream",
                "mr",
                "382",
            ],
        ] {
            let err = parse_for_test(&args).expect_err("conflicting repository selectors");
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
        }
    }

    #[test]
    fn should_use_innermost_remote_option() {
        let parsed = parse_for_test(&[
            "tuicr",
            "--remote",
            "origin",
            "tui",
            "--remote",
            "upstream",
            "pr",
            "382",
            "--remote",
            "staging-upstream",
        ])
        .expect("parse should succeed");
        assert_eq!(parsed.remote.as_deref(), Some("staging-upstream"));
    }

    #[test]
    fn should_reject_remote_for_non_tui_commands() {
        for command in [
            vec!["review", "list"],
            vec!["skill", "export", "dest"],
            vec!["update"],
        ] {
            let mut args = vec!["tuicr", "--remote", "upstream"];
            args.extend(command);
            let err = parse_for_test(&args).expect_err("TUI option on non-TUI command");
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
        }
    }

    #[test]
    fn should_parse_review_list_command() {
        let parsed = parse_for_test(&["tuicr", "review", "list", "--repo", "/tmp/repo"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::List {
                repo: PathBuf::from("/tmp/repo"),
                all: false,
            })
        );
    }

    #[test]
    fn should_parse_review_list_all_flag() {
        let parsed =
            parse_for_test(&["tuicr", "review", "list", "--all"]).expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::List {
                repo: PathBuf::from("."),
                all: true,
            })
        );
    }

    #[test]
    fn should_parse_review_list_by_coordinate() {
        let parsed = parse_for_test(&["tuicr", "review", "list", "--repo", "slatedb/slatedb"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::List {
                repo: PathBuf::from("slatedb/slatedb"),
                all: false,
            })
        );
    }

    #[test]
    fn should_reject_review_json_flag_because_output_is_always_json() {
        let err =
            parse_for_test(&["tuicr", "review", "list", "--json"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::UnknownArgument);
    }

    #[test]
    fn should_parse_review_add_line_comment() {
        let parsed = parse_for_test(&[
            "tuicr",
            "review",
            "add",
            "--session",
            "agavra/tuicr@main/worktree",
            "--target-file",
            "src/main.rs",
            "--line",
            "42",
            "--type",
            "issue",
            "--side",
            "old",
            "Handle the empty case",
        ])
        .expect("parse should succeed");

        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::Add {
                session: "agavra/tuicr@main/worktree".to_string(),
                input: None,
                repo: PathBuf::from("."),
                comment_type: "issue".to_string(),
                file: Some(PathBuf::from("src/main.rs")),
                line: Some(42),
                end_line: None,
                side: LineSideArg::Old,
                username: None,
                content: Some("Handle the empty case".to_string()),
            })
        );
    }

    #[test]
    fn should_parse_review_add_json_input() {
        let parsed = parse_for_test(&[
            "tuicr",
            "review",
            "add",
            "--session",
            "agavra/tuicr@main/worktree",
            "--input",
            r#"{"file":"src/main.rs","line":42,"side":"old","content":"note"}"#,
        ])
        .expect("parse should succeed");

        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::Add {
                session: "agavra/tuicr@main/worktree".to_string(),
                input: Some(
                    r#"{"file":"src/main.rs","line":42,"side":"old","content":"note"}"#.to_string()
                ),
                repo: PathBuf::from("."),
                comment_type: "none".to_string(),
                file: None,
                line: None,
                end_line: None,
                side: LineSideArg::New,
                username: None,
                content: None,
            })
        );
    }

    #[test]
    fn should_parse_review_comments_command() {
        let parsed = parse_for_test(&["tuicr", "review", "comments", "--session", "session.json"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::Comments {
                session: "session.json".to_string(),
                repo: PathBuf::from("."),
            })
        );
    }

    #[test]
    fn should_parse_review_comments_get_alias() {
        let parsed = parse_for_test(&["tuicr", "review", "get", "--session", "session.json"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::Comments {
                session: "session.json".to_string(),
                repo: PathBuf::from("."),
            })
        );
    }

    #[test]
    fn should_reject_force_for_session_cleanup() {
        for args in [
            vec![
                "tuicr",
                "review",
                "rm",
                "--session",
                "session.json",
                "--force",
            ],
            vec!["tuicr", "review", "prune", "--empty", "--force"],
        ] {
            let err = parse_for_test(&args).expect_err("active-session protection has no override");
            assert_eq!(err.kind(), ErrorKind::UnknownArgument);
        }
    }

    #[test]
    fn should_parse_review_rm_command() {
        let parsed = parse_for_test(&[
            "tuicr",
            "review",
            "rm",
            "--session",
            "agavra/tuicr@main/worktree",
            "--empty",
        ])
        .expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::Rm {
                session: "agavra/tuicr@main/worktree".to_string(),
                repo: PathBuf::from("."),
                empty: true,
            })
        );
    }

    #[test]
    fn should_parse_review_prune_older_than_command() {
        let parsed = parse_for_test(&[
            "tuicr",
            "review",
            "prune",
            "--older-than",
            "30d",
            "--repo",
            "agavra/tuicr",
            "--dry-run",
        ])
        .expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::Prune {
                empty: false,
                older_than: Some(Duration::from_secs(30 * 24 * 60 * 60)),
                repo: Some(PathBuf::from("agavra/tuicr")),
                all: false,
                dry_run: true,
            })
        );
    }

    #[test]
    fn should_parse_review_prune_empty_all_command() {
        let parsed = parse_for_test(&["tuicr", "review", "prune", "--empty", "--all"])
            .expect("parse should succeed");
        assert_eq!(
            parsed.review_command,
            Some(ReviewCommand::Prune {
                empty: true,
                older_than: None,
                repo: None,
                all: true,
                dry_run: false,
            })
        );
    }

    #[test]
    fn should_require_one_review_prune_criterion() {
        let err = parse_for_test(&["tuicr", "review", "prune"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument);
        let message = err.to_string();
        assert!(message.contains("<--empty|--older-than <DURATION>>"));
    }

    #[test]
    fn should_reject_multiple_review_prune_criteria() {
        let err = parse_for_test(&["tuicr", "review", "prune", "--empty", "--older-than", "30d"])
            .expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
        let message = err.to_string();
        assert!(message.contains("<--empty|--older-than <DURATION>>"));
    }

    #[test]
    fn should_reject_review_prune_repo_with_all() {
        let err = parse_for_test(&[
            "tuicr",
            "review",
            "prune",
            "--empty",
            "--repo",
            "agavra/tuicr",
            "--all",
        ])
        .expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
        assert!(
            err.to_string()
                .contains("'--repo <PATH|OWNER/REPO>' cannot be used with '--all'")
        );
    }

    #[test]
    fn should_explain_review_prune_scope_and_active_behavior() {
        let err = parse_for_test(&["tuicr", "review", "prune", "--help"])
            .expect_err("help exits through clap");
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let help = err.to_string();
        assert!(help.contains("matching exactly one criterion"));
        assert!(help.contains("Defaults to the current directory; cannot be combined with --all"));
        assert!(help.contains("across all repositories instead of using --repo"));
        assert!(help.contains("Active sessions are skipped, including in dry runs"));
        assert!(!help.contains("--force"));
    }

    #[test]
    fn should_use_symmetric_empty_flag_for_review_rm() {
        let err = parse_for_test(&["tuicr", "review", "rm", "--help"])
            .expect_err("help exits through clap");
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let help = err.to_string();
        assert!(help.contains("--empty"));
        assert!(!help.contains("--if-empty"));
        assert!(help.contains("Active sessions are rejected"));
        assert!(!help.contains("--force"));
    }

    #[test]
    fn should_require_file_for_review_add_line() {
        let err = parse_for_test(&[
            "tuicr",
            "review",
            "add",
            "--session",
            "session",
            "--line",
            "42",
            "note",
        ])
        .expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn should_parse_stdin_flag() {
        let parsed = parse_for_test(&["tuicr", "--stdin"]).expect("parse should succeed");
        assert!(parsed.stdin);
    }

    #[test]
    fn should_reject_stdin_combined_with_file() {
        let err =
            parse_for_test(&["tuicr", "--stdin", "--file", "x.rs"]).expect_err("parse should fail");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }
}
