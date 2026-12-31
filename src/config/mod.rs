use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use toml::Value;

use crate::input::{Action, Binding, KeyContext};
use crate::model::CommentType;

/// Parsed `ignore_whitespace` setting.
///
/// Booleans keep the legacy global modes. `"auto"` selects per-extension
/// comparison using the built-in table plus `[ignore_whitespace_overrides]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreWhitespaceConfig {
    Bool(bool),
    Auto,
}

impl Serialize for IgnoreWhitespaceConfig {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Auto => serializer.serialize_str("auto"),
        }
    }
}

impl<'de> Deserialize<'de> for IgnoreWhitespaceConfig {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct IgnoreWhitespaceVisitor;

        impl serde::de::Visitor<'_> for IgnoreWhitespaceVisitor {
            type Value = IgnoreWhitespaceConfig;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a boolean or \"auto\"")
            }

            fn visit_bool<E>(self, value: bool) -> std::result::Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(IgnoreWhitespaceConfig::Bool(value))
            }

            fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                if value == "auto" {
                    Ok(IgnoreWhitespaceConfig::Auto)
                } else {
                    Err(E::invalid_value(serde::de::Unexpected::Str(value), &self))
                }
            }
        }

        deserializer.deserialize_any(IgnoreWhitespaceVisitor)
    }
}

pub const DEFAULT_LEADER_KEY: char = ';';

/// Lines scrolled per vertical mouse wheel tick when `mouse_scroll_lines` is unset.
pub const DEFAULT_MOUSE_SCROLL_LINES: usize = 3;

/// Largest accepted `mouse_scroll_lines`. Anything above a screenful per tick
/// is almost certainly a typo, and the commit list steps once per line.
pub const MAX_MOUSE_SCROLL_LINES: usize = 100;

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct CommentTypeConfig {
    pub id: String,
    pub label: Option<String>,
    pub definition: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct ForgeConfig {
    /// Prepend `[TYPE] ` to inline review comment bodies on submit so the
    /// reader can see the comment classification at a glance. Defaults to
    /// `true`; set to `false` to send the raw comment body.
    pub comment_type_prefix: bool,
    /// Template for that prefix. `{label}` is the type's label as configured,
    /// `{LABEL}` the same uppercased.
    pub comment_type_format: String,
    /// GitHub search query for the Pull Requests review scope. `None` keeps
    /// `review-requested:@me`. Other forges ignore it.
    pub pr_search: Option<String>,
    /// `per_page` for GitLab's merge request `/diffs` endpoint. Some
    /// self-hosted instances answer HTTP 500 above a lower limit. Other
    /// forges ignore it.
    pub gitlab_diff_page_size: usize,
}

pub const DEFAULT_COMMENT_TYPE_FORMAT: &str = "[{LABEL}] ";

/// `gitlab_diff_page_size` when unset: GitLab's own maximum page size.
pub const DEFAULT_GITLAB_DIFF_PAGE_SIZE: usize = 100;

/// Largest accepted `gitlab_diff_page_size`. GitLab caps `per_page` at 100,
/// so a larger value would quietly get 100 rows back.
pub const MAX_GITLAB_DIFF_PAGE_SIZE: usize = 100;

impl Default for ForgeConfig {
    fn default() -> Self {
        Self {
            comment_type_prefix: true,
            comment_type_format: DEFAULT_COMMENT_TYPE_FORMAT.to_string(),
            pr_search: None,
            gitlab_diff_page_size: DEFAULT_GITLAB_DIFF_PAGE_SIZE,
        }
    }
}

const DEFAULT_EXPORT_INTRO: &str =
    "I reviewed your code and have the following comments. Please address them.";
const DEFAULT_EXPORT_COMMENTS_HEADER: &str = "## Local tuicr Comments";
const DEFAULT_EXPORT_REMOTE_COMMENTS_HEADER: &str = "## Existing GitHub Comments";

/// `[export]` section settings shaping the generated review markdown.
///
/// Every field is optional so "unset" stays distinguishable from "set to the
/// default". That distinction is load-bearing for `legend`, which the older
/// top-level `export_legend` key also feeds: `[export]` may only override it
/// when the section actually names the key.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct ExportConfig {
    /// Intro line above the comment list. An empty string omits it.
    pub intro: Option<String>,
    /// Whether to emit the `Reviewing <scope>` line.
    pub scope_line: Option<bool>,
    /// Whether to emit the `URL:`/`Head:` lines in pull request mode. Kept
    /// separate from `scope_line` because they carry addressable metadata
    /// rather than framing, so trimming the preamble need not drop them.
    pub pr_metadata: Option<bool>,
    /// Heading above locally authored comments. An empty string omits it.
    pub comments_header: Option<String>,
    /// Heading above unresolved remote threads. An empty string omits it.
    pub remote_comments_header: Option<String>,
    /// Whether to emit the `Comment types:` legend.
    pub legend: Option<bool>,
    /// Whether to emit the `## Session: <slug>` header.
    pub session_header: Option<bool>,
    /// Whether to put the commented lines, plus a little surrounding diff,
    /// in a fenced block under each line and range comment.
    pub code_context: Option<bool>,
    /// Comment type ids left out of the export. `"none"` names untyped comments.
    pub exclude_types: Option<Vec<String>>,
}

impl ExportConfig {
    pub fn intro(&self) -> &str {
        self.intro.as_deref().unwrap_or(DEFAULT_EXPORT_INTRO)
    }

    pub fn scope_line(&self) -> bool {
        self.scope_line.unwrap_or(true)
    }

    pub fn pr_metadata(&self) -> bool {
        self.pr_metadata.unwrap_or(true)
    }

    pub fn comments_header(&self) -> &str {
        self.comments_header
            .as_deref()
            .unwrap_or(DEFAULT_EXPORT_COMMENTS_HEADER)
    }

    /// Heading above unresolved remote threads, with the GitHub-named default
    /// when unset. Kept for library callers; the export itself uses
    /// [`Self::remote_comments_header_override`] so an unset key names the
    /// PR's own forge.
    pub fn remote_comments_header(&self) -> &str {
        self.remote_comments_header
            .as_deref()
            .unwrap_or(DEFAULT_EXPORT_REMOTE_COMMENTS_HEADER)
    }

    /// The configured remote-threads heading, if the key is set: `None` when
    /// unset (the caller derives `## Existing <Forge> Comments`), `Some(None)`
    /// when set to `""` (omit the heading), `Some(Some(s))` for a custom one.
    pub fn remote_comments_header_override(&self) -> Option<Option<&str>> {
        self.remote_comments_header
            .as_deref()
            .map(|header| (!header.is_empty()).then_some(header))
    }

    pub fn legend(&self) -> bool {
        self.legend.unwrap_or(true)
    }

    pub fn session_header(&self) -> bool {
        self.session_header.unwrap_or(true)
    }

    pub fn code_context(&self) -> bool {
        self.code_context.unwrap_or(false)
    }

    pub fn excludes(&self, comment_type_id: &str) -> bool {
        self.exclude_types
            .iter()
            .flatten()
            .any(|id| id.eq_ignore_ascii_case(comment_type_id))
    }
}

/// `[generated]` section settings for files that `.gitattributes` marks as
/// code-generated (`linguist-generated` or `gitlab-generated`).
///
/// Both fields are optional so the shipped defaults stay distinguishable from
/// an explicit setting, matching `[export]`. An absent section keeps generated
/// files collapsed by default (`collapse = true`) while still counting them
/// toward review progress (`count = true`).
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct GeneratedConfig {
    /// Whether to hide the diff body of generated files, leaving the header.
    /// Defaults to true. `Space` still expands an individual file.
    pub collapse: Option<bool>,
    /// Whether generated files count toward the reviewed/total progress
    /// indicator. Defaults to true; `false` drops them from both halves.
    /// Deliberately independent of `collapse`: with `count = false`, expanding
    /// a generated file to peek at it must not add it to the denominator, or
    /// review progress would regress as a side effect of looking.
    pub count: Option<bool>,
}

impl GeneratedConfig {
    pub fn collapse(&self) -> bool {
        self.collapse.unwrap_or(true)
    }

    pub fn count(&self) -> bool {
        self.count.unwrap_or(true)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub theme: Option<String>,
    pub theme_dark: Option<String>,
    pub theme_light: Option<String>,
    pub appearance: Option<String>,
    pub backend: Option<String>,
    pub comment_types: Option<Vec<CommentTypeConfig>>,
    pub show_file_list: Option<bool>,
    /// Hide the brand header, idle status footer, and diff frame, and open
    /// on the first file. Defaults to false, which keeps the current UI.
    pub minimal_ui: Option<bool>,
    /// Which side of the diff the file list sits on: `"left"` (the default)
    /// or `"right"`.
    pub file_list_position: Option<String>,
    /// Join single-child directory chains in the file tree. Defaults to false.
    pub compact_folders: Option<bool>,
    /// Whether pull-request CI checks are fetched and shown.
    /// Defaults to false.
    pub show_pr_checks: Option<bool>,
    /// Whether pull-request conversation comments are fetched and shown.
    /// Defaults to true.
    pub show_pr_comments: Option<bool>,
    /// Default visibility for PR review comment threads:
    /// `"unresolved"` (the default), `"all"` or `"hide"`.
    pub pr_comments_visibility: Option<String>,
    /// Whether the inline commit selector pane is visible on startup for
    /// multi-commit reviews. Defaults to true; toggle at runtime with
    /// `<leader>s` or `:set commits!`.
    pub show_commits: Option<bool>,
    /// Whether files already marked reviewed appear in the file tree and the
    /// diff. Defaults to true; toggle at runtime with
    /// [`Action::ToggleShowReviewed`].
    pub show_reviewed: Option<bool>,
    pub diff_view: Option<String>,
    /// Inline commit selector display order: `"descending"` (newest-first,
    /// the default) or `"ascending"` (oldest-first).
    pub commit_order: Option<String>,
    /// Which commits are selected when a multi-commit review first opens:
    /// `"all"` (the default) or `"oldest"` (only the oldest commit, for a
    /// walk-forward per-commit review).
    pub initial_commit_selection: Option<String>,
    pub ignore_whitespace: Option<IgnoreWhitespaceConfig>,
    /// Extension → ignore-whitespace decisions used only when
    /// `ignore_whitespace = "auto"`. Keys are stored already normalized
    /// (ASCII lowercase, no leading dot).
    pub ignore_whitespace_overrides: BTreeMap<String, bool>,
    pub include_untracked: Option<bool>,
    pub staged_markers: Option<bool>,
    pub wrap: Option<bool>,
    /// Where wrapped unified diff rows continue: `"flow"` (the default) or
    /// `"gutter"`.
    pub wrap_style: Option<String>,
    pub relative_line_numbers: Option<bool>,
    /// Emphasize the changed words of paired deletion/addition lines.
    pub word_diff: Option<bool>,
    pub export_legend: Option<bool>,
    pub cursor_line: Option<bool>,
    pub search_highlight: Option<bool>,
    pub mouse: Option<bool>,
    /// Lines scrolled per vertical mouse wheel tick. Defaults to
    /// [`DEFAULT_MOUSE_SCROLL_LINES`]; accepted range is
    /// `1..=MAX_MOUSE_SCROLL_LINES`.
    pub mouse_scroll_lines: Option<usize>,
    /// Enable vim-style modal editing in the review comment text box. When
    /// unset/false the comment box uses the default emacs/readline bindings.
    pub comment_vim: Option<bool>,
    /// Restore the legacy bare `q` quit binding in review modes.
    /// Defaults to false.
    pub q_quits: Option<bool>,
    /// After `r`/`R` marks a file or hunk reviewed, move to the next one
    /// still unreviewed. Defaults to false.
    pub advance_on_reviewed: Option<bool>,
    /// Automatically mark a file reviewed once all of its hunks are marked
    /// reviewed via `R`. Defaults to false.
    pub complete_file_on_hunks: Option<bool>,
    /// What `:wq` / `:x` / `ZZ` do about copying the review to the clipboard
    /// when comments exist: `"ask"` (the default) prompts on `:wq` and copies
    /// on `ZZ`, `"always"` copies without asking, `"never"` quits without
    /// copying. Ignored under `--stdout`, which always exports.
    pub copy_on_quit: Option<String>,
    /// Number of spaces inserted by Tab while typing in the vim comment box.
    /// Defaults to 4 (matching diff tab expansion).
    pub comment_tab_width: Option<usize>,
    pub leader: Option<char>,
    /// Characters to translate before resolving shortcuts.
    #[serde(skip)]
    pub shortcut_map: HashMap<char, char>,
    pub editor: Option<String>,
    pub transparent_background: Option<bool>,
    pub scroll_offset: Option<usize>,
    /// Where `]`/`[` hunk jumps and `}`/`{` file jumps leave their target:
    /// `"visible"` (the default, minimal scroll), `"top"`, or `"center"`.
    pub hunk_jump_align: Option<String>,
    pub review_watch_interval_ms: Option<usize>,
    /// Disabled by default, and `0` disables it too. Ignored for
    /// pull-request reviews and `--all-files` mode.
    pub diff_watch_interval_ms: Option<usize>,
    pub no_update_check: Option<bool>,
    /// Render single-file and pristine views in full-width mode by default.
    /// Pristine `--all-files` mode already defaults to true regardless of
    /// this setting. Defaults to false.
    pub single_file_view: Option<bool>,
    /// Display name stamped on comments authored locally in the TUI, and
    /// used as the "viewer" identity for per-author coloring in the comment
    /// pane. Defaults to `"user"` when unset.
    pub username: Option<String>,
    /// Default for `--remote`: the Git remote whose repository PR operations
    /// use, without a fork-parent lookup. `--remote` and `--repo-url` win, and
    /// a checkout where it does not resolve behaves as if the key were unset.
    pub remote: Option<String>,
    /// Ordered list of clipboard mechanisms to try for `:clip` / visual yank,
    /// e.g. `["arboard", "osc52"]`. Overrides the automatic per-environment
    /// detection. Allowed values: `"arboard"`, `"pbcopy"`, `"subprocess"`
    /// (xclip / wl-copy), `"osc52"`. Omit the key (the default) to keep
    /// automatic detection; an invalid or empty list also falls back to it.
    pub clipboard: Option<Vec<String>>,
    /// Shell command that receives copied text on stdin, tried before
    /// `clipboard`. A command that fails or runs past 5 seconds is killed and
    /// tuicr falls back to the normal order with a status-bar warning.
    pub clipboard_command: Option<String>,
    /// `[forge]` section settings. Always present; `None` means "no override"
    /// and downstream code should treat it as `ForgeConfig::default()`.
    pub forge: Option<ForgeConfig>,
    /// `[export]` section settings. `None` means "no override"; downstream
    /// code should treat it as `ExportConfig::default()`.
    pub export: Option<ExportConfig>,
    /// `[generated]` section settings. `None` means "no override"; downstream
    /// code should treat it as `GeneratedConfig::default()`.
    pub generated: Option<GeneratedConfig>,
    /// `[keys.<context>]` bindings, applied over the built-in keymap.
    #[serde(skip)]
    pub keys: Vec<Binding>,
}

impl AppConfig {
    /// Effective export settings, layering `[export]` over the older
    /// top-level `export_legend`.
    ///
    /// `[export]` wins only for keys it actually names, so a section that
    /// sets just `intro` leaves a configured `export_legend` in force
    /// instead of resetting the legend to its default.
    pub fn resolved_export(&self) -> ExportConfig {
        let mut export = self.export.clone().unwrap_or_default();
        if export.legend.is_none() {
            export.legend = self.export_legend;
        }
        export
    }
}

/// Known top-level config keys. Used to warn about typos.
const KNOWN_KEYS: &[&str] = &[
    "theme",
    "theme_dark",
    "theme_light",
    "appearance",
    "backend",
    "comment_types",
    "show_file_list",
    "minimal_ui",
    "file_list_position",
    "compact_folders",
    "show_pr_checks",
    "show_pr_comments",
    "pr_comments_visibility",
    "show_commits",
    "show_reviewed",
    "diff_view",
    "commit_order",
    "initial_commit_selection",
    "ignore_whitespace",
    "ignore_whitespace_overrides",
    "include_untracked",
    "staged_markers",
    "wrap",
    "wrap_style",
    "relative_line_numbers",
    "word_diff",
    "export_legend",
    "cursor_line",
    "search_highlight",
    "mouse",
    "mouse_scroll_lines",
    "comment_vim",
    "q_quits",
    "advance_on_reviewed",
    "complete_file_on_hunks",
    "copy_on_quit",
    "comment_tab_width",
    "leader",
    "shortcut_map",
    "editor",
    "transparent_background",
    "scroll_offset",
    "hunk_jump_align",
    "review_watch_interval_ms",
    "diff_watch_interval_ms",
    "no_update_check",
    "single_file_view",
    "username",
    "remote",
    "clipboard",
    "clipboard_command",
    "forge",
    "export",
    "generated",
    "keys",
];

const FORGE_KNOWN_KEYS: &[&str] = &[
    "comment_type_prefix",
    "comment_type_format",
    "pr_search",
    "gitlab_diff_page_size",
];

const EXPORT_KNOWN_KEYS: &[&str] = &[
    "intro",
    "scope_line",
    "pr_metadata",
    "comments_header",
    "remote_comments_header",
    "legend",
    "session_header",
    "code_context",
    "exclude_types",
];

const GENERATED_KNOWN_KEYS: &[&str] = &["collapse", "count"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigLoadOutcome {
    pub config: Option<AppConfig>,
    pub warnings: Vec<String>,
}

pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.toml"))
}

pub fn themes_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("themes"))
}

pub fn syntaxes_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("syntaxes"))
}

fn config_path_env_parts() -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    (
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
    )
}

fn config_dir() -> Result<PathBuf> {
    let (xdg_config_home, home, appdata) = config_path_env_parts();
    config_dir_from_parts(xdg_config_home, home, appdata)
}

#[cfg(test)]
fn config_path_from_parts(
    xdg_config_home: Option<PathBuf>,
    home: Option<PathBuf>,
    _appdata: Option<PathBuf>,
) -> Result<PathBuf> {
    Ok(config_dir_from_parts(xdg_config_home, home, _appdata)?.join("config.toml"))
}

#[cfg(test)]
fn themes_dir_from_parts(
    xdg_config_home: Option<PathBuf>,
    home: Option<PathBuf>,
    _appdata: Option<PathBuf>,
) -> Result<PathBuf> {
    config_dir_from_parts(xdg_config_home, home, _appdata).map(|dir| dir.join("themes"))
}

fn config_dir_from_parts(
    _xdg_config_home: Option<PathBuf>,
    _home: Option<PathBuf>,
    _appdata: Option<PathBuf>,
) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let base = _appdata
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| anyhow!("Could not determine APPDATA for config directory"))?;
        return Ok(base.join("tuicr"));
    }

    #[cfg(not(windows))]
    {
        if let Some(base) = _xdg_config_home.filter(|p| !p.as_os_str().is_empty()) {
            return Ok(base.join("tuicr"));
        }

        let home = _home
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| anyhow!("Could not determine HOME for config directory"))?;
        Ok(home.join(".config").join("tuicr"))
    }
}

pub fn load_config() -> Result<ConfigLoadOutcome> {
    let path = config_path()?;
    load_config_from_path(&path)
}

/// Read a string value from the table, pushing a warning if the type is wrong.
fn read_string(table: &toml::Table, key: &str, warnings: &mut Vec<String>) -> Option<String> {
    let val = table.get(key)?;
    if let Some(s) = val.as_str() {
        Some(s.to_string())
    } else {
        warnings.push(format!(
            "Warning: Config key '{key}' must be a string; ignoring value"
        ));
        None
    }
}

/// Read a non-blank string value from the table, pushing a warning if the type
/// is wrong or the value is empty/whitespace-only.
fn read_non_empty_string(
    table: &toml::Table,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let raw = read_string(table, key, warnings)?;
    if raw.trim().is_empty() {
        warnings.push(format!(
            "Warning: Config key '{key}' cannot be empty; ignoring value"
        ));
        return None;
    }
    Some(raw)
}

/// Read a single-character leader key, pushing a warning if the value is unusable.
fn read_leader(table: &toml::Table, warnings: &mut Vec<String>) -> Option<char> {
    let raw = read_string(table, "leader", warnings)?;
    let mut chars = raw.chars();
    match (chars.next(), chars.next()) {
        (Some(leader), None) => Some(leader),
        _ => {
            warnings.push(
                "Warning: Config key 'leader' must be a single character; ignoring value"
                    .to_string(),
            );
            None
        }
    }
}

/// Pair characters by position, rejecting the whole map if a key is ambiguous.
fn parse_shortcut_map(value: &Value, warnings: &mut Vec<String>) -> HashMap<char, char> {
    if let Some([Value::String(from), Value::String(to)]) = value.as_array().map(Vec::as_slice)
        && !from.is_empty()
        && from.chars().count() == to.chars().count()
    {
        let map: HashMap<_, _> = from.chars().zip(to.chars()).collect();
        if map.len() == from.chars().count() {
            return map;
        }
    }
    warnings.push(
        "Warning: Config key 'shortcut_map' expects two nonempty strings of equal length with unique source characters; ignoring value".into(),
    );
    HashMap::new()
}

/// Read a boolean value from the table, pushing a warning if the type is wrong.
fn read_bool(table: &toml::Table, key: &str, warnings: &mut Vec<String>) -> Option<bool> {
    let val = table.get(key)?;
    if let Some(b) = val.as_bool() {
        Some(b)
    } else {
        warnings.push(format!(
            "Warning: Config key '{key}' must be a boolean; ignoring value"
        ));
        None
    }
}

/// Read a non-negative integer value from the table, pushing a warning if the type is wrong.
fn read_usize(table: &toml::Table, key: &str, warnings: &mut Vec<String>) -> Option<usize> {
    let val = table.get(key)?;
    if let Some(n) = val.as_integer() {
        if n >= 0 {
            Some(n as usize)
        } else {
            warnings.push(format!(
                "Warning: Config key '{key}' must be a non-negative integer; ignoring value"
            ));
            None
        }
    } else {
        warnings.push(format!(
            "Warning: Config key '{key}' must be an integer; got '{}', ignoring",
            val
        ));
        None
    }
}

/// Read `mouse_scroll_lines`, pushing a warning if it is outside
/// `1..=MAX_MOUSE_SCROLL_LINES`.
fn read_mouse_scroll_lines(table: &toml::Table, warnings: &mut Vec<String>) -> Option<usize> {
    let lines = read_usize(table, "mouse_scroll_lines", warnings)?;
    if (1..=MAX_MOUSE_SCROLL_LINES).contains(&lines) {
        Some(lines)
    } else {
        warnings.push(format!(
            "Warning: Config key 'mouse_scroll_lines' must be between 1 and {MAX_MOUSE_SCROLL_LINES}; ignoring value"
        ));
        None
    }
}

/// Read a string value constrained to a set of allowed values.
fn read_enum(
    table: &toml::Table,
    key: &str,
    allowed: &[&str],
    warnings: &mut Vec<String>,
) -> Option<String> {
    let raw = read_string(table, key, warnings)?;
    if allowed.contains(&raw.as_str()) {
        Some(raw)
    } else {
        let choices = allowed
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(" or ");
        warnings.push(format!(
            "Warning: Config key '{key}' must be {choices}; got \"{raw}\", ignoring"
        ));
        None
    }
}

fn read_ignore_whitespace(
    table: &toml::Table,
    warnings: &mut Vec<String>,
) -> Option<IgnoreWhitespaceConfig> {
    let val = table.get("ignore_whitespace")?;
    if let Some(b) = val.as_bool() {
        return Some(IgnoreWhitespaceConfig::Bool(b));
    }
    if let Some(s) = val.as_str() {
        if s == "auto" {
            return Some(IgnoreWhitespaceConfig::Auto);
        }
        warnings.push(format!(
            "Warning: Config key 'ignore_whitespace' must be true, false, or \"auto\"; got \"{s}\", ignoring"
        ));
        return None;
    }
    warnings.push(
        "Warning: Config key 'ignore_whitespace' must be a boolean or \"auto\"; ignoring value"
            .to_string(),
    );
    None
}

fn parse_ignore_whitespace_overrides(
    table: &toml::Table,
    warnings: &mut Vec<String>,
) -> Option<BTreeMap<String, bool>> {
    let val = table.get("ignore_whitespace_overrides")?;
    let Some(overrides) = val.as_table() else {
        warnings.push(
            "Warning: Config key 'ignore_whitespace_overrides' must be a table; ignoring value"
                .to_string(),
        );
        return None;
    };

    let mut parsed = BTreeMap::new();
    for (raw_key, value) in overrides {
        let Some(normalized) = normalize_override_extension(raw_key, warnings) else {
            continue;
        };
        let Some(ignore) = value.as_bool() else {
            warnings.push(format!(
                "Warning: Config key 'ignore_whitespace_overrides.{raw_key}' must be a boolean; ignoring value"
            ));
            continue;
        };
        if parsed.contains_key(&normalized) {
            warnings.push(format!(
                "Warning: Config key 'ignore_whitespace_overrides.{raw_key}' collides with already-defined extension '{normalized}'; ignoring value"
            ));
            continue;
        }
        parsed.insert(normalized, ignore);
    }
    Some(parsed)
}

fn normalize_override_extension(raw_key: &str, warnings: &mut Vec<String>) -> Option<String> {
    let key = raw_key.trim();
    let invalid_reason = if key.is_empty() {
        Some("must be a non-empty extension")
    } else if key.starts_with('.') {
        Some("must not start with a dot")
    } else if key.contains('.')
        || key.contains('/')
        || key.contains('\\')
        || key.contains('*')
        || key.contains('?')
        || key.contains('[')
        || key.contains(']')
    {
        Some("must be a single extension without a path or glob")
    } else {
        None
    };
    if let Some(reason) = invalid_reason {
        warnings.push(format!(
            "Warning: Config key 'ignore_whitespace_overrides.{raw_key}' {reason}; ignoring value"
        ));
        return None;
    }
    Some(key.to_ascii_lowercase())
}

/// Read an ordered list of string values, each constrained to a set of allowed
/// values. Order is preserved. Unknown elements are dropped with a warning; a
/// non-array value is rejected with a warning. Returns `None` when the key is
/// absent, is not an array, or yields no valid element — so the caller keeps
/// its default behavior.
fn read_enum_list(
    table: &toml::Table,
    key: &str,
    allowed: &[&str],
    warnings: &mut Vec<String>,
) -> Option<Vec<String>> {
    let val = table.get(key)?;
    let Some(items) = val.as_array() else {
        warnings.push(format!(
            "Warning: Config key '{key}' must be an array of strings; ignoring value"
        ));
        return None;
    };
    let choices = allowed
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" or ");
    let mut result = Vec::new();
    for item in items {
        match item.as_str() {
            Some(s) if allowed.contains(&s) => result.push(s.to_string()),
            Some(s) => warnings.push(format!(
                "Warning: Config key '{key}' entries must be {choices}; got \"{s}\", ignoring"
            )),
            None => warnings.push(format!(
                "Warning: Config key '{key}' entries must be strings; ignoring value"
            )),
        }
    }
    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

fn load_config_from_path(path: &Path) -> Result<ConfigLoadOutcome> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(ConfigLoadOutcome::default()),
        Err(err) => return Err(err.into()),
    };

    let value: Value = toml::from_str(&contents)?;
    let table = value
        .as_table()
        .ok_or_else(|| anyhow!("Config root must be a TOML table"))?;

    let mut warnings = Vec::new();

    let ignore_whitespace = read_ignore_whitespace(table, &mut warnings);
    let parsed_overrides = parse_ignore_whitespace_overrides(table, &mut warnings);
    if parsed_overrides.is_some()
        && !matches!(ignore_whitespace, Some(IgnoreWhitespaceConfig::Auto))
    {
        warnings.push(
            "Warning: Config key 'ignore_whitespace_overrides' is only used when ignore_whitespace = \"auto\"; ignoring table"
                .to_string(),
        );
    }
    let ignore_whitespace_overrides = parsed_overrides.unwrap_or_default();

    let config = AppConfig {
        theme: read_string(table, "theme", &mut warnings),
        theme_dark: read_string(table, "theme_dark", &mut warnings),
        theme_light: read_string(table, "theme_light", &mut warnings),
        appearance: read_string(table, "appearance", &mut warnings),
        backend: read_enum(table, "backend", &["libgit2", "cli"], &mut warnings),
        comment_types: table
            .get("comment_types")
            .and_then(|v| parse_comment_types(v, &mut warnings)),
        show_file_list: read_bool(table, "show_file_list", &mut warnings),
        minimal_ui: read_bool(table, "minimal_ui", &mut warnings),
        file_list_position: read_enum(
            table,
            "file_list_position",
            &["left", "right", "top"],
            &mut warnings,
        ),
        compact_folders: read_bool(table, "compact_folders", &mut warnings),
        show_pr_checks: read_bool(table, "show_pr_checks", &mut warnings),
        show_pr_comments: read_bool(table, "show_pr_comments", &mut warnings),
        pr_comments_visibility: read_enum(
            table,
            "pr_comments_visibility",
            &["unresolved", "all", "hide"],
            &mut warnings,
        ),
        show_commits: read_bool(table, "show_commits", &mut warnings),
        show_reviewed: read_bool(table, "show_reviewed", &mut warnings),
        diff_view: read_enum(
            table,
            "diff_view",
            &["unified", "side-by-side"],
            &mut warnings,
        ),
        relative_line_numbers: read_bool(table, "relative_line_numbers", &mut warnings),
        word_diff: read_bool(table, "word_diff", &mut warnings),
        commit_order: read_enum(
            table,
            "commit_order",
            &["descending", "ascending"],
            &mut warnings,
        ),
        initial_commit_selection: read_enum(
            table,
            "initial_commit_selection",
            &["all", "oldest"],
            &mut warnings,
        ),
        ignore_whitespace,
        ignore_whitespace_overrides,
        include_untracked: read_bool(table, "include_untracked", &mut warnings),
        staged_markers: read_bool(table, "staged_markers", &mut warnings),
        wrap: read_bool(table, "wrap", &mut warnings),
        wrap_style: read_enum(table, "wrap_style", &["flow", "gutter"], &mut warnings),
        export_legend: read_bool(table, "export_legend", &mut warnings),
        cursor_line: read_bool(table, "cursor_line", &mut warnings),
        search_highlight: read_bool(table, "search_highlight", &mut warnings),
        mouse: read_bool(table, "mouse", &mut warnings),
        mouse_scroll_lines: read_mouse_scroll_lines(table, &mut warnings),
        comment_vim: read_bool(table, "comment_vim", &mut warnings),
        q_quits: read_bool(table, "q_quits", &mut warnings),
        advance_on_reviewed: read_bool(table, "advance_on_reviewed", &mut warnings),
        complete_file_on_hunks: read_bool(table, "complete_file_on_hunks", &mut warnings),
        copy_on_quit: read_enum(
            table,
            "copy_on_quit",
            &["ask", "always", "never"],
            &mut warnings,
        ),
        comment_tab_width: read_usize(table, "comment_tab_width", &mut warnings),
        leader: read_leader(table, &mut warnings),
        shortcut_map: table
            .get("shortcut_map")
            .map(|value| parse_shortcut_map(value, &mut warnings))
            .unwrap_or_default(),
        editor: read_string(table, "editor", &mut warnings),
        transparent_background: read_bool(table, "transparent_background", &mut warnings),
        scroll_offset: read_usize(table, "scroll_offset", &mut warnings),
        hunk_jump_align: read_enum(
            table,
            "hunk_jump_align",
            &["visible", "top", "center"],
            &mut warnings,
        ),
        review_watch_interval_ms: read_usize(table, "review_watch_interval_ms", &mut warnings),
        diff_watch_interval_ms: read_usize(table, "diff_watch_interval_ms", &mut warnings),
        no_update_check: read_bool(table, "no_update_check", &mut warnings),
        single_file_view: read_bool(table, "single_file_view", &mut warnings),
        username: read_string(table, "username", &mut warnings),
        remote: read_non_empty_string(table, "remote", &mut warnings),
        clipboard_command: read_non_empty_string(table, "clipboard_command", &mut warnings),
        clipboard: read_enum_list(
            table,
            "clipboard",
            crate::output::markdown::CLIPBOARD_MECHANISMS,
            &mut warnings,
        ),
        forge: table
            .get("forge")
            .and_then(|v| parse_forge(v, &mut warnings)),
        export: table
            .get("export")
            .and_then(|v| parse_export(v, &mut warnings)),
        generated: table
            .get("generated")
            .and_then(|v| parse_generated(v, &mut warnings)),
        keys: table
            .get("keys")
            .map(|v| parse_keys(v, &mut warnings))
            .unwrap_or_default(),
    };

    for key in table.keys() {
        if !KNOWN_KEYS.contains(&key.as_str()) {
            warnings.push(format!("Warning: Unknown config key '{key}', ignoring"));
        }
    }
    warn_unknown_exclude_types(&config, &mut warnings);

    Ok(ConfigLoadOutcome {
        config: Some(config),
        warnings,
    })
}

/// Parse the `[forge]` section, returning `Some` with overridden values when
/// any of the recognized keys are set and `None` when the section is empty (so
/// downstream consumers can fall back to `ForgeConfig::default()`).
fn parse_forge(value: &Value, warnings: &mut Vec<String>) -> Option<ForgeConfig> {
    let Some(table) = value.as_table() else {
        warnings.push("Warning: Config key 'forge' must be a table; ignoring value".to_string());
        return None;
    };

    for key in table.keys() {
        if !FORGE_KNOWN_KEYS.contains(&key.as_str()) {
            warnings.push(format!(
                "Warning: Unknown config key 'forge.{key}', ignoring"
            ));
        }
    }

    let defaults = ForgeConfig::default();
    let mut cfg = defaults.clone();
    let mut any_override = false;

    if let Some(v) = read_section_bool(table, "forge", "comment_type_prefix", warnings) {
        cfg.comment_type_prefix = v;
        any_override = true;
    }

    if let Some(v) = read_section_string(table, "forge", "pr_search", warnings) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            cfg.pr_search = Some(trimmed.to_string());
            any_override = true;
        }
    }

    if let Some(v) = read_section_string(table, "forge", "comment_type_format", warnings) {
        if v.contains("{label}") || v.contains("{LABEL}") {
            cfg.comment_type_format = v;
            any_override = true;
        } else {
            warnings.push(
                "Warning: Config key 'forge.comment_type_format' must contain {label} or {LABEL}; ignoring value"
                    .to_string(),
            );
        }
    }

    if let Some(v) = read_gitlab_diff_page_size(table, warnings) {
        cfg.gitlab_diff_page_size = v;
        any_override = true;
    }

    if any_override { Some(cfg) } else { None }
}

/// Read `forge.gitlab_diff_page_size`, pushing a warning unless it is an
/// integer in `1..=MAX_GITLAB_DIFF_PAGE_SIZE`.
fn read_gitlab_diff_page_size(table: &toml::Table, warnings: &mut Vec<String>) -> Option<usize> {
    let val = table.get("gitlab_diff_page_size")?;
    match val.as_integer() {
        Some(n) if (1..=MAX_GITLAB_DIFF_PAGE_SIZE as i64).contains(&n) => Some(n as usize),
        _ => {
            warnings.push(format!(
                "Warning: Config key 'forge.gitlab_diff_page_size' must be an integer between 1 and {MAX_GITLAB_DIFF_PAGE_SIZE}; got '{val}', ignoring"
            ));
            None
        }
    }
}

/// Parse `[keys.<context>]` tables of `"<keys>" = "<action>"`. An action of
/// `"none"` removes the binding. Key strings are checked when the keymap is
/// built, which knows the leader.
fn parse_keys(value: &Value, warnings: &mut Vec<String>) -> Vec<Binding> {
    let Some(table) = value.as_table() else {
        warnings.push("Warning: Config key 'keys' must be a table; ignoring value".to_string());
        return Vec::new();
    };
    let mut bindings = Vec::new();
    for (context_name, entries) in table {
        let Some(context) = KeyContext::from_name(context_name) else {
            warnings.push(format!(
                "Warning: Unknown config key 'keys.{context_name}', ignoring"
            ));
            continue;
        };
        let Some(entries) = entries.as_table() else {
            warnings.push(format!(
                "Warning: Config key 'keys.{context_name}' must be a table; ignoring value"
            ));
            continue;
        };
        for (keys, action) in entries {
            let Some(name) = action.as_str() else {
                warnings.push(format!(
                    "Warning: keys.{context_name} '{keys}' must name an action; ignoring binding"
                ));
                continue;
            };
            let action = if name == "none" {
                Some(Action::None)
            } else {
                Action::from_name(name)
            };
            match action {
                Some(action) => bindings.push(Binding {
                    context,
                    keys: keys.clone().into(),
                    action,
                }),
                None => warnings.push(format!(
                    "Warning: keys.{context_name} '{keys}': unknown action '{name}'; ignoring binding"
                )),
            }
        }
    }
    bindings
}

/// Parse the `[export]` section. Returns `Some` only when at least one
/// recognized key is set, so an absent or empty section leaves every default —
/// and the older top-level `export_legend` — untouched.
fn parse_export(value: &Value, warnings: &mut Vec<String>) -> Option<ExportConfig> {
    let Some(table) = value.as_table() else {
        warnings.push("Warning: Config key 'export' must be a table; ignoring value".to_string());
        return None;
    };

    for key in table.keys() {
        if !EXPORT_KNOWN_KEYS.contains(&key.as_str()) {
            warnings.push(format!(
                "Warning: Unknown config key 'export.{key}', ignoring"
            ));
        }
    }

    let cfg = ExportConfig {
        intro: read_section_string(table, "export", "intro", warnings),
        scope_line: read_section_bool(table, "export", "scope_line", warnings),
        pr_metadata: read_section_bool(table, "export", "pr_metadata", warnings),
        comments_header: read_section_string(table, "export", "comments_header", warnings),
        remote_comments_header: read_section_string(
            table,
            "export",
            "remote_comments_header",
            warnings,
        ),
        legend: read_section_bool(table, "export", "legend", warnings),
        session_header: read_section_bool(table, "export", "session_header", warnings),
        code_context: read_section_bool(table, "export", "code_context", warnings),
        exclude_types: read_exclude_types(table, warnings),
    };

    if cfg == ExportConfig::default() {
        None
    } else {
        Some(cfg)
    }
}

/// Read `export.exclude_types` as trimmed, lowercased ids, matching how
/// `comment_types` ids are stored.
fn read_exclude_types(table: &toml::Table, warnings: &mut Vec<String>) -> Option<Vec<String>> {
    let val = table.get("exclude_types")?;
    let Some(items) = val.as_array() else {
        warnings.push(
            "Warning: Config key 'export.exclude_types' must be an array of strings; ignoring value"
                .to_string(),
        );
        return None;
    };
    let mut ids = Vec::new();
    for item in items {
        match item.as_str().map(|id| id.trim().to_ascii_lowercase()) {
            Some(id) if id.is_empty() => warnings.push(
                "Warning: Config key 'export.exclude_types' entries cannot be empty; ignoring entry"
                    .to_string(),
            ),
            Some(id) => {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            None => warnings.push(
                "Warning: Config key 'export.exclude_types' entries must be strings; ignoring entry"
                    .to_string(),
            ),
        }
    }
    (!ids.is_empty()).then_some(ids)
}

/// Warn about `export.exclude_types` ids that no `comment_types` entry
/// defines. They still apply, since stored comments may carry such ids.
fn warn_unknown_exclude_types(config: &AppConfig, warnings: &mut Vec<String>) {
    let Some(configured) = config.comment_types.as_deref() else {
        return;
    };
    let excluded = config
        .export
        .as_ref()
        .and_then(|export| export.exclude_types.as_deref())
        .unwrap_or_default();
    for id in excluded {
        if id != CommentType::NONE_ID && !configured.iter().any(|ct| &ct.id == id) {
            let known: Vec<&str> = configured.iter().map(|ct| ct.id.as_str()).collect();
            warnings.push(format!(
                "Warning: Config key 'export.exclude_types' names comment type '{id}', which is not configured; known types: {}",
                known.join(", ")
            ));
        }
    }
}

/// Parse the `[generated]` section. Returns `Some` only when at least one
/// recognized key is set. An absent or empty section keeps the defaults:
/// collapse generated files (`collapse = true`) and count them toward review
/// progress (`count = true`).
fn parse_generated(value: &Value, warnings: &mut Vec<String>) -> Option<GeneratedConfig> {
    let Some(table) = value.as_table() else {
        warnings
            .push("Warning: Config key 'generated' must be a table; ignoring value".to_string());
        return None;
    };

    for key in table.keys() {
        if !GENERATED_KNOWN_KEYS.contains(&key.as_str()) {
            warnings.push(format!(
                "Warning: Unknown config key 'generated.{key}', ignoring"
            ));
        }
    }

    let cfg = GeneratedConfig {
        collapse: read_section_bool(table, "generated", "collapse", warnings),
        count: read_section_bool(table, "generated", "count", warnings),
    };

    if cfg == GeneratedConfig::default() {
        None
    } else {
        Some(cfg)
    }
}

/// Like `read_bool`, but emits a `<section>.<key>` qualified warning so the
/// user can locate the misconfigured field.
fn read_section_bool(
    table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<bool> {
    let val = table.get(key)?;
    if let Some(b) = val.as_bool() {
        Some(b)
    } else {
        warnings.push(format!(
            "Warning: Config key '{section}.{key}' must be a boolean; ignoring value"
        ));
        None
    }
}

/// Like `read_string`, but emits a `<section>.<key>` qualified warning.
fn read_section_string(
    table: &toml::Table,
    section: &str,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let val = table.get(key)?;
    if let Some(s) = val.as_str() {
        Some(s.to_string())
    } else {
        warnings.push(format!(
            "Warning: Config key '{section}.{key}' must be a string; ignoring value"
        ));
        None
    }
}

fn parse_comment_types(
    value: &Value,
    warnings: &mut Vec<String>,
) -> Option<Vec<CommentTypeConfig>> {
    let Some(items) = value.as_array() else {
        warnings.push(
            "Warning: Config key 'comment_types' must be an array of objects; ignoring value"
                .to_string(),
        );
        return None;
    };

    let mut parsed = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    for (index, item) in items.iter().enumerate() {
        let Some(entry) = item.as_table() else {
            warnings.push(format!(
                "Warning: Config key 'comment_types[{index}]' must be an object; ignoring entry"
            ));
            continue;
        };

        for key in entry.keys() {
            if key != "id" && key != "label" && key != "definition" && key != "color" {
                warnings.push(format!(
                    "Warning: Unknown key 'comment_types[{index}].{key}', ignoring"
                ));
            }
        }

        let Some(id_raw) = entry.get("id").and_then(Value::as_str) else {
            warnings.push(format!(
                "Warning: Config key 'comment_types[{index}].id' must be a string; ignoring entry"
            ));
            continue;
        };

        let id = id_raw.trim().to_ascii_lowercase();
        if id.is_empty() {
            warnings.push(format!(
                "Warning: Config key 'comment_types[{index}].id' cannot be empty; ignoring entry"
            ));
            continue;
        }

        if seen_ids.contains(&id) {
            warnings.push(format!(
                "Warning: Duplicate comment type id '{id}' in config; ignoring duplicate entry"
            ));
            continue;
        }

        let label = parse_optional_nonempty_string(entry, "label", index, warnings);
        let definition = parse_optional_nonempty_string(entry, "definition", index, warnings);

        let color = match entry.get("color") {
            None => None,
            Some(raw) => match raw.as_str() {
                Some(text) => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        warnings.push(format!(
                            "Warning: Config key 'comment_types[{index}].color' cannot be empty; ignoring value"
                        ));
                        None
                    } else if crate::theme::parse_color_value(trimmed).is_none() {
                        warnings.push(format!(
                            "Warning: Config key 'comment_types[{index}].color' must be a named color or #RRGGBB; ignoring value"
                        ));
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                }
                None => {
                    warnings.push(format!(
                        "Warning: Config key 'comment_types[{index}].color' must be a string; ignoring value"
                    ));
                    None
                }
            },
        };

        seen_ids.insert(id.clone());
        parsed.push(CommentTypeConfig {
            id,
            label,
            definition,
            color,
        });
    }

    if parsed.is_empty() {
        warnings.push(
            "Warning: Config key 'comment_types' contains no valid entries; using defaults"
                .to_string(),
        );
        None
    } else {
        Some(parsed)
    }
}

/// Parse an optional non-empty string field from a comment_types entry.
fn parse_optional_nonempty_string(
    entry: &toml::Table,
    field: &str,
    index: usize,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let raw = entry.get(field)?;
    match raw.as_str() {
        Some(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                warnings.push(format!(
                    "Warning: Config key 'comment_types[{index}].{field}' cannot be empty; ignoring value"
                ));
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        None => {
            warnings.push(format!(
                "Warning: Config key 'comment_types[{index}].{field}' must be a string; ignoring value"
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn should_round_trip_ignore_whitespace_config() {
        for value in [
            IgnoreWhitespaceConfig::Bool(true),
            IgnoreWhitespaceConfig::Bool(false),
            IgnoreWhitespaceConfig::Auto,
        ] {
            let config = AppConfig {
                ignore_whitespace: Some(value.clone()),
                ..AppConfig::default()
            };
            let json = serde_json::to_string(&config).expect("serialize json");
            let back: AppConfig = serde_json::from_str(&json).expect("deserialize json");
            assert_eq!(back.ignore_whitespace, Some(value.clone()));
            let toml = toml::to_string(&config).expect("serialize toml");
            let back: AppConfig = toml::from_str(&toml).expect("deserialize toml");
            assert_eq!(back.ignore_whitespace, Some(value));
        }
    }

    /// Helper: write a config file, parse it, and return the outcome.
    fn parse_config(toml_content: &str) -> ConfigLoadOutcome {
        let dir = tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, toml_content).expect("failed to write config");
        load_config_from_path(&path).expect("config should parse")
    }

    #[test]
    fn should_return_none_when_config_file_missing() {
        let dir = tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        let outcome = load_config_from_path(&path).expect("missing config should not fail");
        assert_eq!(outcome.config, None);
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_load_theme_from_valid_toml() {
        let outcome = parse_config("theme = \"light\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.theme.as_deref()),
            Some("light")
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_load_theme_variants_and_appearance_from_valid_toml() {
        let outcome = parse_config(
            "theme_dark = \"gruvbox-dark\"\ntheme_light = \"gruvbox-light\"\nappearance = \"system\"\n",
        );
        let cfg = outcome.config.as_ref().unwrap();
        assert_eq!(cfg.theme_dark.as_deref(), Some("gruvbox-dark"));
        assert_eq!(cfg.theme_light.as_deref(), Some("gruvbox-light"));
        assert_eq!(cfg.appearance.as_deref(), Some("system"));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_backend_option() {
        let cli = parse_config("backend = \"cli\"\n");
        assert_eq!(
            cli.config.as_ref().and_then(|cfg| cfg.backend.as_deref()),
            Some("cli")
        );
        assert!(cli.warnings.is_empty());

        let libgit2 = parse_config("backend = \"libgit2\"\n");
        assert_eq!(
            libgit2
                .config
                .as_ref()
                .and_then(|cfg| cfg.backend.as_deref()),
            Some("libgit2")
        );
        assert!(libgit2.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_invalid_backend_option() {
        let outcome = parse_config("backend = \"gitoxide\"\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'backend' must be \"libgit2\" or \"cli\"; got \"gitoxide\", ignoring"
        );
    }

    #[test]
    fn should_warn_and_ignore_backend_with_invalid_type() {
        let outcome = parse_config("backend = true\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'backend' must be a string; ignoring value"
        );
    }

    // clipboard

    #[test]
    fn should_parse_clipboard_ordered_list() {
        let outcome = parse_config("clipboard = [\"arboard\", \"osc52\"]\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.clipboard.clone()),
            Some(vec!["arboard".to_string(), "osc52".to_string()])
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_clipboard_to_none_when_absent() {
        let outcome = parse_config("");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.clipboard.clone())
                .is_none()
        );
    }

    #[test]
    fn should_drop_invalid_clipboard_elements_with_warning() {
        let outcome = parse_config("clipboard = [\"arboard\", \"nope\"]\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.clipboard.clone()),
            Some(vec!["arboard".to_string()])
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert!(
            outcome.warnings[0].contains("clipboard") && outcome.warnings[0].contains("arboard"),
            "warning should name the key and allowed values: {}",
            outcome.warnings[0]
        );
    }

    #[test]
    fn should_warn_and_ignore_clipboard_with_wrong_type() {
        let outcome = parse_config("clipboard = true\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'clipboard' must be an array of strings; ignoring value"
        );
    }

    #[test]
    fn should_ignore_bare_string_clipboard_value() {
        let outcome = parse_config("clipboard = \"arboard\"\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn should_treat_empty_clipboard_list_as_auto() {
        let outcome = parse_config("clipboard = []\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_treat_all_invalid_clipboard_list_as_auto() {
        let outcome = parse_config("clipboard = [\"nope\", \"nada\"]\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.clipboard.clone()),
            None
        );
        assert_eq!(outcome.warnings.len(), 2);
    }

    #[test]
    fn should_parse_remote() {
        let outcome = parse_config("remote = \"origin\"\n");
        assert_eq!(
            outcome.config.and_then(|cfg| cfg.remote),
            Some("origin".to_string())
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_blank_remote() {
        let outcome = parse_config("remote = \"\"\n");
        assert_eq!(outcome.config.and_then(|cfg| cfg.remote), None);
        assert_eq!(
            outcome.warnings,
            ["Warning: Config key 'remote' cannot be empty; ignoring value"]
        );
    }

    #[test]
    fn should_parse_clipboard_command() {
        let outcome = parse_config("clipboard_command = \"tmux load-buffer -\"\n");
        assert_eq!(
            outcome.config.and_then(|cfg| cfg.clipboard_command),
            Some("tmux load-buffer -".to_string())
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_blank_clipboard_command() {
        for raw in ["", "   \t "] {
            let outcome = parse_config(&format!("clipboard_command = \"{raw}\"\n"));
            assert_eq!(
                outcome.config.and_then(|cfg| cfg.clipboard_command),
                None,
                "expected None for {raw:?}"
            );
            assert_eq!(outcome.warnings.len(), 1);
            assert_eq!(
                outcome.warnings[0],
                "Warning: Config key 'clipboard_command' cannot be empty; ignoring value"
            );
        }
    }

    #[test]
    fn should_parse_empty_config_as_defaults() {
        let outcome = parse_config("");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_error_on_invalid_toml() {
        let dir = tempdir().expect("failed to create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, "theme =\n").expect("failed to write config");
        let result = load_config_from_path(&path);
        assert!(result.is_err(), "invalid TOML should return error");
    }

    #[test]
    fn should_warn_on_unknown_keys_and_keep_known_values() {
        let outcome = parse_config("theme = \"light\"\nthemes = \"typo\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.theme.as_deref()),
            Some("light")
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Unknown config key 'themes', ignoring"
        );
    }

    #[test]
    fn should_warn_on_unknown_keys_only_and_use_defaults() {
        let outcome = parse_config("themes = \"typo\"\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Unknown config key 'themes', ignoring"
        );
    }

    #[test]
    fn should_warn_and_ignore_theme_with_invalid_type() {
        let outcome = parse_config("theme = 123\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'theme' must be a string; ignoring value"
        );
    }

    #[test]
    fn should_warn_and_ignore_theme_dark_with_invalid_type() {
        let outcome = parse_config("theme_dark = 123\n");
        assert_eq!(outcome.config, Some(AppConfig::default()));
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'theme_dark' must be a string; ignoring value"
        );
    }

    #[test]
    fn should_parse_compact_folders_and_reject_invalid_types() {
        for value in [true, false] {
            let outcome = parse_config(&format!("compact_folders = {value}\n"));
            assert_eq!(outcome.config.unwrap().compact_folders, Some(value));
            assert!(outcome.warnings.is_empty());
        }
        let outcome = parse_config("compact_folders = \"yes\"\n");
        assert_eq!(outcome.config.unwrap().compact_folders, None);
        assert_eq!(outcome.warnings.len(), 1);
    }

    // show_file_list

    #[test]
    fn should_parse_show_file_list_false() {
        let outcome = parse_config("show_file_list = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_file_list),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_show_file_list_with_invalid_type() {
        let outcome = parse_config("show_file_list = \"no\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_file_list),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn should_parse_minimal_ui() {
        let absent = parse_config("mouse = true\n");
        assert_eq!(absent.config.unwrap().minimal_ui, None);
        assert!(absent.warnings.is_empty());

        for value in [true, false] {
            let outcome = parse_config(&format!("minimal_ui = {value}\n"));
            assert_eq!(outcome.config.unwrap().minimal_ui, Some(value));
            assert!(outcome.warnings.is_empty());
        }

        let outcome = parse_config("minimal_ui = \"yes\"\n");
        assert_eq!(outcome.config.unwrap().minimal_ui, None);
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Config key 'minimal_ui' must be a boolean; ignoring value"]
        );
    }

    // file_list_position

    fn file_list_position(outcome: &ConfigLoadOutcome) -> Option<&str> {
        outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.file_list_position.as_deref())
    }

    #[test]
    fn should_parse_file_list_position_left() {
        let outcome = parse_config("file_list_position = \"left\"\n");
        assert_eq!(file_list_position(&outcome), Some("left"));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_file_list_position_right() {
        let outcome = parse_config("file_list_position = \"right\"\n");
        assert_eq!(file_list_position(&outcome), Some("right"));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_file_list_position_top() {
        let outcome = parse_config("file_list_position = \"top\"\n");
        assert_eq!(file_list_position(&outcome), Some("top"));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_leave_file_list_position_unset_by_default() {
        let outcome = parse_config("wrap = true\n");
        assert_eq!(file_list_position(&outcome), None);
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_file_list_position_with_invalid_value() {
        let outcome = parse_config("file_list_position = \"bottom\"\n");
        assert_eq!(file_list_position(&outcome), None);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'file_list_position' must be \"left\" or \"right\" or \"top\"; got \"bottom\", ignoring"
        );
    }

    // show_pr_checks

    #[test]
    fn should_parse_show_pr_checks_false() {
        let outcome = parse_config("show_pr_checks = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_pr_checks),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_show_pr_checks_with_invalid_type() {
        let outcome = parse_config("show_pr_checks = \"no\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_pr_checks),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Config key 'show_pr_checks' must be a boolean; ignoring value"]
        );
    }

    // show_pr_comments

    #[test]
    fn should_parse_show_pr_comments_false() {
        let outcome = parse_config("show_pr_comments = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_pr_comments),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_show_pr_comments_with_invalid_type() {
        let outcome = parse_config("show_pr_comments = \"no\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_pr_comments),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Config key 'show_pr_comments' must be a boolean; ignoring value"]
        );
    }

    // show_commits

    #[test]
    fn should_parse_show_commits_false() {
        let outcome = parse_config("show_commits = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_commits),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_show_commits_with_invalid_type() {
        let outcome = parse_config("show_commits = \"no\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_commits),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    // show_reviewed

    #[test]
    fn should_parse_show_reviewed_false() {
        let outcome = parse_config("show_reviewed = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_reviewed),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_show_reviewed_with_invalid_type() {
        let outcome = parse_config("show_reviewed = \"no\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.show_reviewed),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn should_parse_word_diff() {
        let outcome = parse_config("word_diff = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.word_diff),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_relative_line_numbers() {
        let outcome = parse_config("relative_line_numbers = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.relative_line_numbers),
            Some(true)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_wrap_style() {
        let outcome = parse_config("wrap_style = \"gutter\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.wrap_style.as_deref()),
            Some("gutter")
        );
        assert!(outcome.warnings.is_empty());
    }

    // diff_view

    #[test]
    fn should_parse_diff_view_side_by_side() {
        let outcome = parse_config("diff_view = \"side-by-side\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_view.as_deref()),
            Some("side-by-side")
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_diff_view_unified() {
        let outcome = parse_config("diff_view = \"unified\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_view.as_deref()),
            Some("unified")
        );
        assert!(outcome.warnings.is_empty());
    }

    // commit_order / initial_commit_selection

    #[test]
    fn should_parse_commit_order_ascending() {
        let outcome = parse_config("commit_order = \"ascending\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.commit_order.as_deref()),
            Some("ascending")
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_commit_order_with_invalid_value() {
        let outcome = parse_config("commit_order = \"sideways\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.commit_order.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("\"descending\" or \"ascending\""));
    }

    #[test]
    fn should_parse_initial_commit_selection_oldest() {
        let outcome = parse_config("initial_commit_selection = \"oldest\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.initial_commit_selection.as_deref()),
            Some("oldest")
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_initial_commit_selection_with_invalid_value() {
        let outcome = parse_config("initial_commit_selection = \"newest\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.initial_commit_selection.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("\"all\" or \"oldest\""));
    }

    #[test]
    fn should_warn_and_ignore_diff_view_with_invalid_value() {
        let outcome = parse_config("diff_view = \"split\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_view.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("\"unified\" or \"side-by-side\""));
    }

    #[test]
    fn should_warn_and_ignore_diff_view_with_invalid_type() {
        let outcome = parse_config("diff_view = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_view.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'diff_view' must be a string; ignoring value"
        );
    }

    // pr_comments_visibility

    #[test]
    fn should_parse_pr_comments_visibility_values() {
        for value in ["unresolved", "all", "hide"] {
            let outcome = parse_config(&format!("pr_comments_visibility = \"{value}\"\n"));
            assert_eq!(
                outcome
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.pr_comments_visibility.as_deref()),
                Some(value)
            );
            assert!(outcome.warnings.is_empty(), "{value} should parse cleanly");
        }
    }

    #[test]
    fn should_warn_and_ignore_pr_comments_visibility_with_invalid_value() {
        let outcome = parse_config("pr_comments_visibility = \"shown\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.pr_comments_visibility.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("\"unresolved\" or \"all\" or \"hide\""));
    }

    #[test]
    fn should_warn_and_ignore_pr_comments_visibility_with_invalid_type() {
        let outcome = parse_config("pr_comments_visibility = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.pr_comments_visibility.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'pr_comments_visibility' must be a string; ignoring value"
        );
    }

    // ignore_whitespace

    #[test]
    fn should_parse_ignore_whitespace_true() {
        let outcome = parse_config("ignore_whitespace = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.ignore_whitespace.clone()),
            Some(IgnoreWhitespaceConfig::Bool(true))
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_ignore_whitespace_false() {
        let outcome = parse_config("ignore_whitespace = false\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.ignore_whitespace.clone()),
            Some(IgnoreWhitespaceConfig::Bool(false))
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_ignore_whitespace_auto() {
        let outcome = parse_config("ignore_whitespace = \"auto\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.ignore_whitespace.clone()),
            Some(IgnoreWhitespaceConfig::Auto)
        );
        assert!(
            outcome
                .config
                .as_ref()
                .map(|cfg| cfg.ignore_whitespace_overrides.is_empty())
                .unwrap_or(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_ignore_whitespace_auto_with_explicit_overrides() {
        let outcome = parse_config(
            "ignore_whitespace = \"auto\"\n\
             [ignore_whitespace_overrides]\n\
             rs = false\n\
             custom = true\n",
        );
        let config = outcome.config.expect("config should parse");
        assert_eq!(config.ignore_whitespace, Some(IgnoreWhitespaceConfig::Auto));
        assert_eq!(config.ignore_whitespace_overrides.get("rs"), Some(&false));
        assert_eq!(
            config.ignore_whitespace_overrides.get("custom"),
            Some(&true)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_empty_ignore_whitespace_overrides_table() {
        let outcome = parse_config(
            "ignore_whitespace = \"auto\"\n\
             [ignore_whitespace_overrides]\n",
        );
        let config = outcome.config.expect("config should parse");
        assert_eq!(config.ignore_whitespace, Some(IgnoreWhitespaceConfig::Auto));
        assert!(config.ignore_whitespace_overrides.is_empty());
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_when_ignore_whitespace_overrides_are_inactive() {
        let outcome = parse_config(
            "ignore_whitespace = true\n\
             [ignore_whitespace_overrides]\n\
             rs = false\n",
        );
        let config = outcome.config.expect("config should parse");
        assert_eq!(
            config.ignore_whitespace,
            Some(IgnoreWhitespaceConfig::Bool(true))
        );
        assert_eq!(config.ignore_whitespace_overrides.get("rs"), Some(&false));
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'ignore_whitespace_overrides' is only used when ignore_whitespace = \"auto\"; ignoring table"
        );
    }

    #[test]
    fn should_normalize_override_extension_case() {
        let outcome = parse_config(
            "ignore_whitespace = \"auto\"\n\
             [ignore_whitespace_overrides]\n\
             RS = false\n",
        );
        let config = outcome.config.expect("config should parse");
        assert_eq!(config.ignore_whitespace_overrides.get("rs"), Some(&false));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_malformed_override_keys() {
        let outcome = parse_config(
            "ignore_whitespace = \"auto\"\n\
             [ignore_whitespace_overrides]\n\
             \"\" = true\n\
             \".rs\" = true\n\
             \"src/foo\" = true\n\
             \"*.json\" = true\n\
             \"tar.gz\" = true\n\
             custom = true\n",
        );
        let config = outcome.config.expect("config should parse");
        assert_eq!(
            config.ignore_whitespace_overrides.get("custom"),
            Some(&true)
        );
        assert_eq!(config.ignore_whitespace_overrides.len(), 1);
        assert_eq!(outcome.warnings.len(), 5);
        assert!(
            outcome
                .warnings
                .iter()
                .all(|warning| warning.contains("ignore_whitespace_overrides"))
        );
    }

    #[test]
    fn should_warn_and_ignore_normalized_override_collisions() {
        let outcome = parse_config(
            "ignore_whitespace = \"auto\"\n\
             [ignore_whitespace_overrides]\n\
             RS = true\n\
             rs = false\n",
        );
        let config = outcome.config.expect("config should parse");
        assert_eq!(config.ignore_whitespace_overrides.len(), 1);
        assert!(config.ignore_whitespace_overrides.contains_key("rs"));
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("collides with already-defined extension 'rs'"));
    }

    #[test]
    fn should_warn_and_ignore_override_with_invalid_type() {
        let outcome = parse_config(
            "ignore_whitespace = \"auto\"\n\
             [ignore_whitespace_overrides]\n\
             rs = \"yes\"\n\
             custom = 1\n",
        );
        let config = outcome.config.expect("config should parse");
        assert!(config.ignore_whitespace_overrides.is_empty());
        assert_eq!(outcome.warnings.len(), 2);
        assert!(
            outcome
                .warnings
                .iter()
                .all(|warning| warning.contains("must be a boolean"))
        );
    }

    #[test]
    fn should_warn_and_ignore_ignore_whitespace_with_invalid_type() {
        let outcome = parse_config("ignore_whitespace = 1\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.ignore_whitespace.clone()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'ignore_whitespace' must be a boolean or \"auto\"; ignoring value"
        );
    }

    #[test]
    fn should_warn_and_ignore_ignore_whitespace_with_invalid_string() {
        let outcome = parse_config("ignore_whitespace = \"yes\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.ignore_whitespace.clone()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'ignore_whitespace' must be true, false, or \"auto\"; got \"yes\", ignoring"
        );
    }

    // include_untracked

    #[test]
    fn should_parse_include_untracked_true() {
        let outcome = parse_config("include_untracked = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.include_untracked),
            Some(true)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_include_untracked_false() {
        let outcome = parse_config("include_untracked = false\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.include_untracked),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_include_untracked_with_invalid_type() {
        let outcome = parse_config("include_untracked = \"yes\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.include_untracked),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'include_untracked' must be a boolean; ignoring value"
        );
    }

    #[test]
    fn should_parse_staged_markers() {
        for enabled in [false, true] {
            let outcome = parse_config(&format!("staged_markers = {enabled}\n"));
            assert_eq!(
                outcome.config.and_then(|cfg| cfg.staged_markers),
                Some(enabled)
            );
            assert!(outcome.warnings.is_empty());
        }
    }

    // wrap

    #[test]
    fn should_parse_wrap_true() {
        let outcome = parse_config("wrap = true\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.wrap), Some(true));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_wrap_false() {
        let outcome = parse_config("wrap = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.wrap),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_wrap_with_invalid_type() {
        let outcome = parse_config("wrap = \"yes\"\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.wrap), None);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'wrap' must be a boolean; ignoring value"
        );
    }

    // review_watch_interval_ms

    #[test]
    fn should_parse_review_watch_interval_ms() {
        let outcome = parse_config("review_watch_interval_ms = 250\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.review_watch_interval_ms),
            Some(250)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_zero_review_watch_interval_ms_to_allow_disable() {
        let outcome = parse_config("review_watch_interval_ms = 0\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.review_watch_interval_ms),
            Some(0)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_negative_review_watch_interval_ms() {
        let outcome = parse_config("review_watch_interval_ms = -1\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.review_watch_interval_ms),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'review_watch_interval_ms' must be a non-negative integer; ignoring value"
        );
    }

    // diff_watch_interval_ms

    #[test]
    fn should_parse_diff_watch_interval_ms() {
        let outcome = parse_config("diff_watch_interval_ms = 250\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_watch_interval_ms),
            Some(250)
        );
        assert!(outcome.warnings.is_empty());
    }

    /// Unlike `review_watch_interval_ms`, this feature must default to off:
    /// an absent key must parse to `None`, not a positive interval.
    #[test]
    fn should_default_diff_watch_interval_ms_to_none_when_absent() {
        let outcome = parse_config("theme = \"dark\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_watch_interval_ms),
            None
        );
    }

    #[test]
    fn should_parse_zero_diff_watch_interval_ms_to_allow_disable() {
        let outcome = parse_config("diff_watch_interval_ms = 0\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_watch_interval_ms),
            Some(0)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_negative_diff_watch_interval_ms() {
        let outcome = parse_config("diff_watch_interval_ms = -1\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.diff_watch_interval_ms),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'diff_watch_interval_ms' must be a non-negative integer; ignoring value"
        );
    }

    // mouse

    #[test]
    fn should_parse_mouse_true() {
        let outcome = parse_config("mouse = true\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.mouse),
            Some(true)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_mouse_to_none() {
        let outcome = parse_config("\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.mouse), None);
    }

    #[test]
    fn should_warn_and_ignore_mouse_with_invalid_type() {
        let outcome = parse_config("mouse = \"on\"\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.mouse), None);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'mouse' must be a boolean; ignoring value"
        );
    }

    // keys

    #[test]
    fn should_parse_key_bindings_per_context() {
        let outcome = parse_config(
            "[keys.normal]\n\"<C-s>\" = \"submit\"\n\"Y\" = \"none\"\n[keys.file-tree]\nH = \"toggle-show-reviewed\"\n",
        );
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let keys = outcome.config.map(|cfg| cfg.keys).unwrap_or_default();
        assert_eq!(
            keys,
            vec![
                Binding::new(KeyContext::FileTree, "H", Action::ToggleShowReviewed),
                Binding::new(KeyContext::Normal, "<C-s>", Action::SubmitPicker),
                Binding::new(KeyContext::Normal, "Y", Action::None),
            ]
        );
    }

    #[test]
    fn should_warn_and_skip_bad_key_bindings() {
        let outcome = parse_config(
            "[keys.normal]\nx = \"no-such-action\"\ny = 3\n[keys.nowhere]\nz = \"quit\"\n",
        );
        assert_eq!(outcome.config.map(|cfg| cfg.keys), Some(Vec::new()));
        assert_eq!(
            outcome.warnings,
            vec![
                "Warning: keys.normal 'x': unknown action 'no-such-action'; ignoring binding"
                    .to_string(),
                "Warning: keys.normal 'y' must name an action; ignoring binding".to_string(),
                "Warning: Unknown config key 'keys.nowhere', ignoring".to_string(),
            ]
        );
    }

    // q_quits

    #[test]
    fn should_parse_q_quits_true() {
        let outcome = parse_config("q_quits = true\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.q_quits),
            Some(true)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_q_quits_to_none() {
        let outcome = parse_config("\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.q_quits), None);
    }

    #[test]
    fn should_warn_and_ignore_q_quits_with_invalid_type() {
        let outcome = parse_config("q_quits = \"yes\"\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.q_quits), None);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'q_quits' must be a boolean; ignoring value"
        );
    }

    // advance_on_reviewed

    #[test]
    fn should_parse_advance_on_reviewed() {
        let outcome = parse_config("advance_on_reviewed = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.advance_on_reviewed),
            Some(true)
        );
        assert!(outcome.warnings.is_empty());
    }

    // complete_file_on_hunks

    #[test]
    fn should_parse_complete_file_on_hunks() {
        let outcome = parse_config("complete_file_on_hunks = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.complete_file_on_hunks),
            Some(true)
        );
        assert!(outcome.warnings.is_empty());
    }

    // copy_on_quit

    #[test]
    fn should_parse_each_copy_on_quit_value() {
        for value in ["ask", "always", "never"] {
            let outcome = parse_config(&format!("copy_on_quit = \"{value}\"\n"));
            assert_eq!(
                outcome
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.copy_on_quit.as_deref()),
                Some(value)
            );
            assert!(outcome.warnings.is_empty());
        }
    }

    #[test]
    fn should_default_copy_on_quit_to_none() {
        let outcome = parse_config("\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.copy_on_quit.as_deref()),
            None
        );
    }

    #[test]
    fn should_warn_and_ignore_copy_on_quit_with_invalid_value() {
        let outcome = parse_config("copy_on_quit = \"sometimes\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.copy_on_quit.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'copy_on_quit' must be \"ask\" or \"always\" or \"never\"; got \"sometimes\", ignoring"
        );
    }

    #[test]
    fn should_warn_and_ignore_copy_on_quit_with_invalid_type() {
        let outcome = parse_config("copy_on_quit = false\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.copy_on_quit.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn should_pair_shortcut_map_by_character_and_reject_ambiguous_maps() {
        let valid = parse_config(r#"shortcut_map = ["ожО", "j;J"]"#);
        assert!(valid.warnings.is_empty());
        assert_eq!(
            valid.config.unwrap().shortcut_map,
            HashMap::from([('о', 'j'), ('ж', ';'), ('О', 'J')])
        );

        for value in [
            r#""ru""#,
            r#"["", ""]"#,
            r#"["о", "jk"]"#,
            r#"["оо", "jk"]"#,
        ] {
            let invalid = parse_config(&format!("shortcut_map = {value}"));
            assert!(invalid.config.unwrap().shortcut_map.is_empty());
            assert_eq!(invalid.warnings.len(), 1);
            assert!(invalid.warnings[0].contains("shortcut_map"));
        }
    }

    // leader

    #[test]
    fn should_parse_single_character_leader() {
        let outcome = parse_config("leader = \",\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.leader),
            Some(',')
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_multi_character_leader() {
        let outcome = parse_config("leader = \",,\"\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.leader), None);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'leader' must be a single character; ignoring value"
        );
    }

    #[test]
    fn should_warn_and_ignore_leader_with_invalid_type() {
        let outcome = parse_config("leader = true\n");
        assert_eq!(outcome.config.as_ref().and_then(|cfg| cfg.leader), None);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'leader' must be a string; ignoring value"
        );
    }

    // editor

    #[test]
    fn should_parse_editor_command_with_args() {
        let outcome = parse_config("editor = \"code -w\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.editor.clone()),
            Some("code -w".to_string())
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_editor_with_invalid_type() {
        let outcome = parse_config("editor = 42\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.editor.clone()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'editor' must be a string; ignoring value"
        );
    }

    // no_update_check

    #[test]
    fn should_parse_no_update_check_true() {
        let outcome = parse_config("no_update_check = true\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.no_update_check),
            Some(true)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_no_update_check_false() {
        let outcome = parse_config("no_update_check = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.no_update_check),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_no_update_check_to_none() {
        let outcome = parse_config("\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.no_update_check),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_no_update_check_with_invalid_type() {
        let outcome = parse_config("no_update_check = \"yes\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.no_update_check),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Config key 'no_update_check' must be a boolean; ignoring value"
        );
    }

    // export_legend

    #[test]
    fn should_parse_export_legend_false() {
        let outcome = parse_config("export_legend = false\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.export_legend),
            Some(false)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_export_legend_to_none() {
        let outcome = parse_config("\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.export_legend),
            None
        );
    }

    // scroll_offset

    #[test]
    fn should_parse_scroll_offset() {
        let outcome = parse_config("scroll_offset = 4\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.scroll_offset),
            Some(4)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_scroll_offset_with_invalid_type() {
        let outcome = parse_config("scroll_offset = \"four\"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.scroll_offset),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    // hunk_jump_align

    #[test]
    fn should_parse_hunk_jump_align() {
        for value in ["visible", "top", "center"] {
            let outcome = parse_config(&format!("hunk_jump_align = \"{value}\"\n"));
            assert_eq!(
                outcome
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.hunk_jump_align.as_deref()),
                Some(value)
            );
            assert!(outcome.warnings.is_empty());
        }
    }

    #[test]
    fn should_warn_and_ignore_hunk_jump_align_with_invalid_value() {
        let outcome = parse_config("hunk_jump_align = \"middle\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.hunk_jump_align.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[test]
    fn should_warn_and_ignore_hunk_jump_align_with_invalid_type() {
        let outcome = parse_config("hunk_jump_align = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.hunk_jump_align.as_deref()),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    // mouse_scroll_lines

    #[test]
    fn should_parse_mouse_scroll_lines() {
        let outcome = parse_config("mouse_scroll_lines = 1\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.mouse_scroll_lines),
            Some(1)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_accept_mouse_scroll_lines_at_the_upper_bound() {
        let outcome = parse_config(&format!("mouse_scroll_lines = {MAX_MOUSE_SCROLL_LINES}\n"));
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.mouse_scroll_lines),
            Some(MAX_MOUSE_SCROLL_LINES)
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_mouse_scroll_lines_to_none_when_absent() {
        let outcome = parse_config("mouse = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.mouse_scroll_lines),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_out_of_range_mouse_scroll_lines() {
        for value in ["0", &(MAX_MOUSE_SCROLL_LINES + 1).to_string()] {
            let outcome = parse_config(&format!("mouse_scroll_lines = {value}\n"));
            assert_eq!(
                outcome
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.mouse_scroll_lines),
                None,
                "mouse_scroll_lines = {value} should be ignored"
            );
            assert_eq!(
                outcome.warnings,
                vec![format!(
                    "Warning: Config key 'mouse_scroll_lines' must be between 1 and {MAX_MOUSE_SCROLL_LINES}; ignoring value"
                )]
            );
        }
    }

    #[test]
    fn should_warn_and_ignore_negative_mouse_scroll_lines() {
        let outcome = parse_config("mouse_scroll_lines = -1\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.mouse_scroll_lines),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec![
                "Warning: Config key 'mouse_scroll_lines' must be a non-negative integer; ignoring value"
                    .to_string()
            ]
        );
    }

    #[test]
    fn should_warn_and_ignore_mouse_scroll_lines_with_invalid_type() {
        let outcome = parse_config("mouse_scroll_lines = \"one\"\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.mouse_scroll_lines),
            None
        );
        assert_eq!(outcome.warnings.len(), 1);
    }

    // comment_types

    #[test]
    fn should_parse_comment_types_from_array_of_objects() {
        let outcome = parse_config(
            r#"comment_types = [
  { id = "note", label = "question", definition = "ask for clarification", color = "yellow" },
  { id = "issue" }
]"#,
        );
        let comment_types = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.comment_types.as_ref())
            .expect("comment types should be set");

        assert_eq!(comment_types.len(), 2);
        assert_eq!(comment_types[0].id, "note");
        assert_eq!(comment_types[0].label.as_deref(), Some("question"));
        assert_eq!(
            comment_types[0].definition.as_deref(),
            Some("ask for clarification")
        );
        assert_eq!(comment_types[0].color.as_deref(), Some("yellow"));
        assert_eq!(comment_types[1].id, "issue");
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_invalid_comment_type_entries() {
        let outcome = parse_config(
            r#"comment_types = [
  { id = "" },
  { id = "note" },
  { id = "NOTE" },
  42
]"#,
        );
        let comment_types = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.comment_types.as_ref())
            .expect("comment types should be set");

        assert_eq!(comment_types.len(), 1);
        assert_eq!(comment_types[0].id, "note");
        assert_eq!(outcome.warnings.len(), 3);
    }

    // forge

    #[test]
    fn should_default_forge_to_none_when_section_missing() {
        let outcome = parse_config("");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.forge.clone()),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_forge_section_overriding_defaults() {
        let outcome = parse_config(
            r#"[forge]
comment_type_prefix = false
"#,
        );
        let forge = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.forge.clone())
            .expect("forge section should parse");
        assert!(!forge.comment_type_prefix);
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_forge_comment_type_format() {
        let outcome = parse_config("[forge]\ncomment_type_format = \"**{label}:** \"\n");
        let forge = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.forge.clone())
            .expect("forge section should parse");
        assert_eq!(forge.comment_type_format, "**{label}:** ");
        assert!(forge.comment_type_prefix);
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_and_ignore_comment_type_format_without_placeholder() {
        let outcome = parse_config("[forge]\ncomment_type_format = \"note: \"\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.forge.clone()),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec![
                "Warning: Config key 'forge.comment_type_format' must contain {label} or {LABEL}; ignoring value"
                    .to_string()
            ]
        );
    }

    #[test]
    fn should_default_forge_to_none_when_section_is_empty_table() {
        // An empty `[forge]` block does not override anything; downstream
        // consumers fall back to defaults.
        let outcome = parse_config("[forge]\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.forge.clone()),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_on_unknown_forge_keys() {
        let outcome = parse_config(
            r#"[forge]
comment_type_prefix = false
foo = "bar"
"#,
        );
        let forge = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.forge.clone())
            .expect("forge section should parse");
        assert!(!forge.comment_type_prefix);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(
            outcome.warnings[0],
            "Warning: Unknown config key 'forge.foo', ignoring"
        );
    }

    #[test]
    fn should_warn_and_ignore_forge_value_with_wrong_type() {
        let outcome = parse_config(
            r#"[forge]
comment_type_prefix = "yes"
"#,
        );
        // Wrong-type fields fall back to defaults; with no other overrides
        // the section is `None`.
        assert!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.forge.clone())
                .is_none()
        );
        assert_eq!(outcome.warnings.len(), 1);
        assert!(
            outcome.warnings[0].contains("forge.comment_type_prefix"),
            "warning should be qualified, got {:?}",
            outcome.warnings[0]
        );
    }

    #[test]
    fn should_warn_when_forge_is_not_a_table() {
        let outcome = parse_config("forge = true\n");
        assert!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.forge.clone())
                .is_none()
        );
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Config key 'forge' must be a table; ignoring value".to_string()]
        );
    }

    #[test]
    fn forge_defaults_enable_comment_type_prefix() {
        let cfg = ForgeConfig::default();
        assert!(cfg.comment_type_prefix);
        assert!(cfg.pr_search.is_none());
    }

    #[test]
    fn should_parse_forge_pr_search() {
        let outcome = parse_config(
            r#"[forge]
pr_search = "review-requested:@me draft:false status:success"
"#,
        );
        let forge = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.forge.clone())
            .expect("forge section should parse");
        assert_eq!(
            forge.pr_search.as_deref(),
            Some("review-requested:@me draft:false status:success")
        );
        assert!(forge.comment_type_prefix);
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_ignore_blank_forge_pr_search() {
        for source in [
            r#"[forge]
pr_search = ""
"#,
            r#"[forge]
pr_search = "   "
"#,
        ] {
            let outcome = parse_config(source);
            assert!(
                outcome
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.forge.clone())
                    .is_none(),
                "blank pr_search should leave the forge section unset: {source:?}"
            );
            assert!(outcome.warnings.is_empty());
        }
    }

    #[test]
    fn should_warn_on_non_string_forge_pr_search() {
        let outcome = parse_config(
            r#"[forge]
pr_search = 1
"#,
        );
        assert!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.forge.clone())
                .is_none()
        );
        assert_eq!(
            outcome.warnings,
            vec![
                "Warning: Config key 'forge.pr_search' must be a string; ignoring value"
                    .to_string()
            ]
        );
    }

    #[test]
    fn should_default_gitlab_diff_page_size_to_gitlabs_maximum() {
        assert_eq!(
            ForgeConfig::default().gitlab_diff_page_size,
            DEFAULT_GITLAB_DIFF_PAGE_SIZE
        );
        assert_eq!(DEFAULT_GITLAB_DIFF_PAGE_SIZE, 100);
    }

    #[test]
    fn should_parse_forge_gitlab_diff_page_size() {
        for size in [1, 30, 100] {
            let outcome = parse_config(&format!("[forge]\ngitlab_diff_page_size = {size}\n"));
            assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
            let forge = outcome.config.and_then(|cfg| cfg.forge).unwrap();
            assert_eq!(forge.gitlab_diff_page_size, size);
            // The other [forge] keys keep their defaults.
            assert_eq!(
                ForgeConfig {
                    gitlab_diff_page_size: DEFAULT_GITLAB_DIFF_PAGE_SIZE,
                    ..forge
                },
                ForgeConfig::default()
            );
        }
    }

    #[test]
    fn should_warn_and_ignore_unusable_gitlab_diff_page_size() {
        for (value, shown) in [
            ("0", "0"),
            ("101", "101"),
            ("-5", "-5"),
            ("\"30\"", "\"30\""),
            ("30.5", "30.5"),
        ] {
            let outcome = parse_config(&format!("[forge]\ngitlab_diff_page_size = {value}\n"));
            assert!(
                outcome
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.forge.clone())
                    .is_none(),
                "{value} should leave the forge section unset"
            );
            assert_eq!(
                outcome.warnings,
                vec![format!(
                    "Warning: Config key 'forge.gitlab_diff_page_size' must be an integer between 1 and 100; got '{shown}', ignoring"
                )],
                "{value}"
            );
        }
    }

    #[test]
    fn should_warn_and_ignore_invalid_comment_type_color() {
        let outcome = parse_config(
            r#"comment_types = [
  { id = "note", color = "not-a-color" }
]"#,
        );
        let comment_types = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.comment_types.as_ref())
            .expect("comment types should be set");

        assert_eq!(comment_types.len(), 1);
        assert_eq!(comment_types[0].id, "note");
        assert_eq!(comment_types[0].color, None);
        assert_eq!(outcome.warnings.len(), 1);
    }

    // export

    #[test]
    fn export_accessors_fall_back_to_shipped_defaults() {
        // Locks the defaults to the strings tuicr has always emitted, so a
        // config-layer change cannot silently alter existing exports.
        let cfg = ExportConfig::default();
        assert_eq!(
            cfg.intro(),
            "I reviewed your code and have the following comments. Please address them."
        );
        assert!(cfg.scope_line());
        assert!(cfg.pr_metadata());
        assert_eq!(cfg.comments_header(), "## Local tuicr Comments");
        assert_eq!(cfg.remote_comments_header(), "## Existing GitHub Comments");
        assert_eq!(cfg.remote_comments_header_override(), None);
        assert!(cfg.legend());
        assert!(!cfg.code_context());
    }

    #[test]
    fn should_leave_remote_comments_header_override_unset_by_default() {
        let cfg = ExportConfig::default();
        assert_eq!(cfg.remote_comments_header_override(), None);
    }

    #[test]
    fn should_omit_remote_comments_header_when_set_to_empty_string() {
        let cfg = ExportConfig {
            remote_comments_header: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(cfg.remote_comments_header_override(), Some(None));
        // The legacy accessor still reports the raw (empty) value.
        assert_eq!(cfg.remote_comments_header(), "");
    }

    #[test]
    fn should_return_custom_remote_comments_header_override() {
        let cfg = ExportConfig {
            remote_comments_header: Some("## Upstream".to_string()),
            ..Default::default()
        };
        assert_eq!(
            cfg.remote_comments_header_override(),
            Some(Some("## Upstream"))
        );
    }

    #[test]
    fn should_default_export_to_none_when_section_missing() {
        let outcome = parse_config("");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.export.clone()),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_export_to_none_when_section_is_empty_table() {
        let outcome = parse_config("[export]\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.export.clone()),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_export_section_overriding_defaults() {
        // `r###` because the TOML contains `"##`, which would close `r#"…"#`.
        let outcome = parse_config(
            r###"[export]
intro = "Code review comments:"
scope_line = false
pr_metadata = false
comments_header = "## Comments"
remote_comments_header = "## Upstream"
legend = false
session_header = false
code_context = true
"###,
        );
        let export = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.export.clone())
            .expect("export section should parse");
        assert_eq!(export.intro(), "Code review comments:");
        assert!(!export.scope_line());
        assert!(!export.pr_metadata());
        assert_eq!(export.comments_header(), "## Comments");
        assert_eq!(export.remote_comments_header(), "## Upstream");
        assert!(!export.legend());
        assert!(!export.session_header());
        assert!(export.code_context());
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_export_exclude_types_as_lowercased_ids() {
        let outcome = parse_config(
            r#"comment_types = [{ id = "agent" }, { id = "pr" }]

[export]
exclude_types = [" PR ", "None", "pr"]
"#,
        );
        let export = outcome
            .config
            .as_ref()
            .map(AppConfig::resolved_export)
            .expect("config should parse");
        assert_eq!(
            export.exclude_types,
            Some(vec!["pr".to_string(), "none".to_string()])
        );
        assert!(export.excludes("pr"));
        assert!(export.excludes("PR"));
        assert!(export.excludes(CommentType::NONE_ID));
        assert!(!export.excludes("agent"));
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn should_exclude_nothing_by_default() {
        let export = ExportConfig::default();
        assert!(!export.excludes("pr"));
        assert!(!export.excludes(CommentType::NONE_ID));
    }

    #[test]
    fn should_warn_on_invalid_export_exclude_types_entries() {
        let outcome = parse_config(
            r#"[export]
exclude_types = ["pr", "", 3]
"#,
        );
        let export = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.export.clone())
            .expect("export section should parse");
        assert_eq!(export.exclude_types, Some(vec!["pr".to_string()]));
        assert_eq!(outcome.warnings.len(), 2, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("cannot be empty"));
        assert!(outcome.warnings[1].contains("must be strings"));
    }

    #[test]
    fn should_warn_when_export_exclude_types_is_not_an_array() {
        let outcome = parse_config(
            r#"[export]
exclude_types = "pr"
"#,
        );
        assert!(outcome.config.as_ref().unwrap().export.is_none());
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("export.exclude_types"));
        assert!(outcome.warnings[0].contains("must be an array of strings"));
    }

    #[test]
    fn should_warn_but_keep_export_exclude_types_that_name_no_configured_type() {
        let outcome = parse_config(
            r#"comment_types = [{ id = "agent" }, { id = "pr" }]

[export]
exclude_types = ["rp", "none"]
"#,
        );
        let export = outcome.config.as_ref().unwrap().resolved_export();
        assert!(export.excludes("rp"));
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("'rp'"));
        assert!(outcome.warnings[0].contains("known types: agent, pr"));
    }

    #[test]
    fn should_not_warn_about_export_exclude_types_without_comment_types() {
        let outcome = parse_config(
            r#"[export]
exclude_types = ["pr"]
"#,
        );
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn should_treat_empty_export_strings_as_explicit_overrides() {
        // An empty string means "omit this line", which is distinct from the
        // key being absent. The accessor must not fall back to the default.
        let outcome = parse_config(
            r#"[export]
intro = ""
comments_header = ""
"#,
        );
        let export = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.export.clone())
            .expect("export section should parse");
        assert_eq!(export.intro(), "");
        assert_eq!(export.comments_header(), "");
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_leave_unset_export_keys_as_none_for_legacy_precedence() {
        // Setting only `intro` must not materialize a `legend` value, or the
        // top-level `export_legend` key would be silently overridden.
        let outcome = parse_config(
            r#"export_legend = false

[export]
intro = "Notes:"
"#,
        );
        let cfg = outcome.config.as_ref().expect("config should parse");
        let export = cfg.export.clone().expect("export section should parse");
        assert_eq!(export.legend, None);
        assert_eq!(cfg.export_legend, Some(false));
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_warn_on_unknown_export_keys() {
        let outcome = parse_config(
            r#"[export]
intro = "Notes:"
preamble = "typo"
"#,
        );
        let export = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.export.clone())
            .expect("export section should parse");
        assert_eq!(export.intro(), "Notes:");
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Unknown config key 'export.preamble', ignoring".to_string()]
        );
    }

    #[test]
    fn should_warn_and_ignore_export_string_with_invalid_type() {
        let outcome = parse_config(
            r#"[export]
intro = 42
"#,
        );
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.export.clone()),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Config key 'export.intro' must be a string; ignoring value".to_string()]
        );
    }

    #[test]
    fn should_warn_and_ignore_export_bool_with_invalid_type() {
        let outcome = parse_config(
            r#"[export]
scope_line = "no"
"#,
        );
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.export.clone()),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec![
                "Warning: Config key 'export.scope_line' must be a boolean; ignoring value"
                    .to_string()
            ]
        );
    }

    #[test]
    fn should_warn_when_export_is_not_a_table() {
        let outcome = parse_config("export = true\n");
        assert_eq!(
            outcome.config.as_ref().and_then(|cfg| cfg.export.clone()),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Config key 'export' must be a table; ignoring value".to_string()]
        );
    }

    // generated

    #[test]
    fn generated_accessors_default_to_collapsing_and_counting() {
        // An absent `[generated]` section collapses generated files and
        // still counts them toward review progress.
        let cfg = GeneratedConfig::default();
        assert!(cfg.collapse());
        assert!(cfg.count());
    }

    #[test]
    fn should_default_generated_to_none_when_section_missing() {
        let outcome = parse_config("");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.generated.clone()),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_default_generated_to_none_when_section_is_empty_table() {
        let outcome = parse_config("[generated]\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.generated.clone()),
            None
        );
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_parse_generated_section_overriding_defaults() {
        let outcome = parse_config(
            r#"[generated]
collapse = false
count = false
"#,
        );
        let generated = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.generated.clone())
            .expect("generated section should parse");
        assert_eq!(generated.collapse, Some(false));
        assert!(!generated.collapse());
        assert_eq!(generated.count, Some(false));
        assert!(!generated.count());
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn should_leave_unset_generated_keys_as_none() {
        let outcome = parse_config(
            r#"[generated]
collapse = true
"#,
        );
        let generated = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.generated.clone())
            .expect("generated section should parse");
        assert_eq!(generated.collapse, Some(true));
        assert!(generated.collapse());
        assert_eq!(generated.count, None);
        assert!(generated.count());
    }

    #[test]
    fn should_warn_on_unknown_generated_keys() {
        let outcome = parse_config(
            r#"[generated]
collapse = true
patterns = ["*.pb.go"]
"#,
        );
        let generated = outcome
            .config
            .as_ref()
            .and_then(|cfg| cfg.generated.clone())
            .expect("generated section should parse");
        assert!(generated.collapse());
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Unknown config key 'generated.patterns', ignoring".to_string()]
        );
    }

    #[test]
    fn should_warn_and_ignore_generated_bool_with_invalid_type() {
        let outcome = parse_config(
            r#"[generated]
collapse = "yes"
"#,
        );
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.generated.clone()),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec![
                "Warning: Config key 'generated.collapse' must be a boolean; ignoring value"
                    .to_string()
            ]
        );
    }

    #[test]
    fn should_warn_when_generated_is_not_a_table() {
        let outcome = parse_config("generated = true\n");
        assert_eq!(
            outcome
                .config
                .as_ref()
                .and_then(|cfg| cfg.generated.clone()),
            None
        );
        assert_eq!(
            outcome.warnings,
            vec!["Warning: Config key 'generated' must be a table; ignoring value".to_string()]
        );
    }

    // resolved export precedence

    #[test]
    fn should_default_resolved_export_to_shipped_behavior() {
        let cfg = parse_config("").config.expect("config should parse");
        let export = cfg.resolved_export();
        assert!(export.legend());
        assert!(export.scope_line());
        assert!(export.pr_metadata());
    }

    #[test]
    fn should_resolve_export_legend_from_the_legacy_flat_key() {
        let cfg = parse_config("export_legend = false\n")
            .config
            .expect("config should parse");
        assert!(!cfg.resolved_export().legend());
    }

    #[test]
    fn should_let_export_section_override_the_legacy_legend_key() {
        let cfg = parse_config("export_legend = false\n\n[export]\nlegend = true\n")
            .config
            .expect("config should parse");
        assert!(cfg.resolved_export().legend());
    }

    #[test]
    fn should_keep_legacy_legend_when_export_section_omits_it() {
        // Guards the regression a fully-populated overrides struct would
        // cause: adding `[export]` just to trim the intro must not switch
        // the legend back on.
        let cfg = parse_config("export_legend = false\n\n[export]\nintro = \"\"\n")
            .config
            .expect("config should parse");
        let export = cfg.resolved_export();
        assert!(!export.legend());
        assert_eq!(export.intro(), "");
    }

    // config path resolution

    #[cfg(not(windows))]
    #[test]
    fn should_use_xdg_config_home_when_set() {
        let path = config_path_from_parts(
            Some(PathBuf::from("/tmp/xdg-config")),
            Some(PathBuf::from("/tmp/home")),
            None,
        )
        .expect("config path should resolve");

        assert_eq!(path, PathBuf::from("/tmp/xdg-config/tuicr/config.toml"));
    }

    #[cfg(not(windows))]
    #[test]
    fn should_fallback_to_home_dot_config_when_xdg_unset() {
        let path = config_path_from_parts(None, Some(PathBuf::from("/home/tester")), None)
            .expect("config path should resolve");

        assert_eq!(
            path,
            PathBuf::from("/home/tester/.config/tuicr/config.toml")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn should_ignore_empty_xdg_config_home() {
        let path = config_path_from_parts(
            Some(PathBuf::from("")),
            Some(PathBuf::from("/home/tester")),
            None,
        )
        .expect("config path should resolve");

        assert_eq!(
            path,
            PathBuf::from("/home/tester/.config/tuicr/config.toml")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn should_append_tuicr_config_toml_suffix() {
        let path = config_path_from_parts(
            Some(PathBuf::from("/tmp/xdg-config")),
            Some(PathBuf::from("/tmp/home")),
            None,
        )
        .expect("config path should resolve");

        assert!(path.ends_with(Path::new("tuicr").join("config.toml")));
    }

    #[cfg(not(windows))]
    #[test]
    fn should_use_xdg_themes_dir_when_set() {
        let path = themes_dir_from_parts(
            Some(PathBuf::from("/tmp/xdg-config")),
            Some(PathBuf::from("/tmp/home")),
            None,
        )
        .expect("themes dir should resolve");

        assert_eq!(path, PathBuf::from("/tmp/xdg-config/tuicr/themes"));
    }

    #[cfg(not(windows))]
    #[test]
    fn should_fallback_to_home_dot_config_themes_dir_when_xdg_unset() {
        let path = themes_dir_from_parts(None, Some(PathBuf::from("/home/tester")), None)
            .expect("themes dir should resolve");

        assert_eq!(path, PathBuf::from("/home/tester/.config/tuicr/themes"));
    }

    #[cfg(windows)]
    #[test]
    fn should_use_windows_appdata_base_dir() {
        let path = config_path_from_parts(
            Some(PathBuf::from(r"C:\xdg\ignored")),
            Some(PathBuf::from(r"C:\Users\tester")),
            Some(PathBuf::from(r"C:\Users\tester\AppData\Roaming")),
        )
        .expect("config path should resolve");

        assert_eq!(
            path,
            PathBuf::from(r"C:\Users\tester\AppData\Roaming\tuicr\config.toml")
        );
    }

    #[cfg(windows)]
    #[test]
    fn should_use_windows_appdata_themes_dir() {
        let path = themes_dir_from_parts(
            Some(PathBuf::from(r"C:\xdg\ignored")),
            Some(PathBuf::from(r"C:\Users\tester")),
            Some(PathBuf::from(r"C:\Users\tester\AppData\Roaming")),
        )
        .expect("themes dir should resolve");

        assert_eq!(
            path,
            PathBuf::from(r"C:\Users\tester\AppData\Roaming\tuicr\themes")
        );
    }
}
