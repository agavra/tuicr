mod cmark;

use ratatui::style::{Color, Modifier, Style};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;
use two_face::theme::EmbeddedThemeName;

#[cfg(test)]
use crate::model::diff_types::DiffFile;
use crate::model::diff_types::{DiffHunk, LineOrigin};

/// A single line of highlighted spans (style + text pairs).
pub(crate) type HighlightedSpans = Vec<(Style, String)>;

/// Per-line highlight results for a file: `Some` if the line was highlighted, `None` on failure.
pub(crate) type HighlightedLines = Vec<Option<HighlightedSpans>>;

/// Whether `path` belongs to a "container" syntax that embeds other languages
/// and so needs the full file (not just a hunk slice) in scope before its
/// nested grammars activate.
///
/// Sublime-syntax grammars start in a `main` context entered at the top of the
/// file. For Vue, syntect stays in `text.html.vue`'s outer scope until it
/// sees `<template>`, `<script>`, or `<style>`. Same shape for Svelte / PHP / ERB
/// templates: anything inside a nested block in a hunk that doesn't include
/// the opening tag will fall back to the theme's default foreground.
///
/// Container extensions kept narrow. `html` and `md` are intentionally
/// omitted: the vast majority of changes in those files are outside any
/// embedded-language block, so paying the full-file cost on every diff would
/// be a net regression. Add only when an extension is overwhelmingly used as
/// a container (i.e. most hunks live inside a nested grammar).
pub(crate) fn needs_full_file_highlight(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    // `get_syntax` matches extensions case-insensitively, so this must too.
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "vue"       // text.html.vue: HTML + JS/TS + CSS blocks
        | "svelte"  // source.svelte: HTML + JS/TS + CSS blocks
        | "php"     // text.html.php: outer HTML, switches at <?php
        | "erb" // text.html.erb: outer HTML, switches at <% %>
    )
}

/// Oniguruma's process-wide cap on backtracking steps per match attempt, in place of
/// its 10,000,000-step default. Some Markdown lines with inline code send it into
/// a catastrophic backtracking loop. This could be as low as 1000 but that is not much
/// faster in benchmarks than 100,000, so setting it to that for extra headroom.
const ONIGURUMA_RETRY_LIMIT: std::os::raw::c_ulong = 100_000;

/// Applies [`ONIGURUMA_RETRY_LIMIT`] once per process.
fn cap_oniguruma_retry_limit() {
    unsafe extern "C" {
        fn onig_set_retry_limit_in_match(limit: std::os::raw::c_ulong) -> std::os::raw::c_int;
    }

    static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    INIT.get_or_init(|| {
        // SAFETY: writes one C global, takes no pointers, has no preconditions.
        unsafe {
            onig_set_retry_limit_in_match(ONIGURUMA_RETRY_LIMIT);
        }
    });
}

/// The embedded grammars plus any loaded by [`load_user_syntaxes`].
static USER_SYNTAX_SET: OnceLock<syntect::parsing::SyntaxSet> = OnceLock::new();

/// Add every `*.sublime-syntax` file in `dir` to the grammars highlighters use,
/// for languages the embedded set lacks. Call once at startup, before the first
/// highlighter is built. Returns a warning per file that fails to parse.
pub fn load_user_syntaxes(dir: &Path) -> Vec<String> {
    let (set, warnings) = build_syntax_set_with(dir);
    if let Some(set) = set {
        let _ = USER_SYNTAX_SET.set(set);
    }
    warnings
}

/// The embedded set plus `dir`'s grammars, or `None` when `dir` holds none:
/// relinking the embedded set costs ~200ms, so an absent or empty `dir` skips it.
fn build_syntax_set_with(dir: &Path) -> (Option<syntect::parsing::SyntaxSet>, Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (None, Vec::new());
    };
    let mut paths: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "sublime-syntax"))
        .collect();
    if paths.is_empty() {
        return (None, Vec::new());
    }
    paths.sort();

    let mut warnings = Vec::new();
    let mut builder = two_face::syntax::extra_newlines().into_builder();
    for path in paths {
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| {
                reject_panicking_grammar(&text)?;
                let stem = path.file_stem().and_then(|stem| stem.to_str());
                syntect::parsing::SyntaxDefinition::load_from_str(&text, true, stem)
                    .map_err(|e| e.to_string())
            })
            .and_then(|definition| {
                // syntect validates `match` regexes on load but compiles
                // `first_line_match` lazily, panicking on every unknown-extension file.
                match definition
                    .first_line_match
                    .as_deref()
                    .and_then(syntect::parsing::Regex::try_compile)
                {
                    Some(e) => Err(format!("invalid first_line_match: {e}")),
                    None => Ok(definition),
                }
            });
        match parsed {
            Ok(definition) => builder.add(definition),
            Err(e) => warnings.push(format!("Failed to load syntax {}: {e}", path.display())),
        }
    }
    (Some(builder.build()), warnings)
}

/// Reject the grammar shapes that make syntect panic or overflow the stack
/// while parsing.
///
/// `catch_unwind` cannot recover: the panic happens under syntect's global scope
/// repository lock and poisons it, so every later highlight would panic too.
/// The shapes are an empty context list nested in a `push`/`set` list
/// (`push: [[]]`), a non-string `escape`, and `variables` that refer to each
/// other in a cycle, which syntect expands forever.
fn reject_panicking_grammar(text: &str) -> Result<(), String> {
    use yaml_rust::{Yaml, YamlLoader};

    fn check(node: &Yaml) -> Result<(), String> {
        match node {
            Yaml::Hash(map) => {
                for (key, value) in map {
                    match key.as_str() {
                        Some("push" | "set")
                            if value
                                .as_vec()
                                .and_then(|list| list.first())
                                .and_then(Yaml::as_vec)
                                .is_some_and(|inner| inner.is_empty()) =>
                        {
                            return Err("empty context list in `push`/`set`".to_string());
                        }
                        // Only a rule (a map with a string `match`) has an `escape`
                        // key; elsewhere it is a context name, whose body is a list.
                        Some("escape")
                            if map.keys().any(|k| k.as_str() == Some("match"))
                                && value.as_str().is_none() =>
                        {
                            return Err("`escape` must be a string".to_string());
                        }
                        _ => {}
                    }
                    check(value)?;
                }
                Ok(())
            }
            Yaml::Array(items) => items.iter().try_for_each(check),
            _ => Ok(()),
        }
    }

    // Malformed YAML is left to syntect, which reports it as an error.
    match YamlLoader::load_from_str(text) {
        Ok(docs) => {
            docs.iter().try_for_each(check)?;
            docs.first().map_or(Ok(()), reject_cyclic_variables)
        }
        Err(_) => Ok(()),
    }
}

fn reject_cyclic_variables(grammar: &yaml_rust::Yaml) -> Result<(), String> {
    let Some(variables) = grammar["variables"].as_hash() else {
        return Ok(());
    };
    let reference = regex::Regex::new(r"\{\{([A-Za-z0-9_]+)\}\}").expect("valid pattern");
    let mut unresolved: HashMap<&str, Vec<&str>> = variables
        .iter()
        .filter_map(|(name, value)| {
            let references = reference
                .captures_iter(value.as_str()?)
                .map(|captures| captures.extract::<1>().1[0])
                .collect();
            Some((name.as_str()?, references))
        })
        .collect();
    // Drop the variables that need no unresolved one until none is left to
    // drop. What remains is a cycle and the variables that lead into it.
    loop {
        let before = unresolved.len();
        let names: HashSet<&str> = unresolved.keys().copied().collect();
        unresolved.retain(|_, references| references.iter().any(|name| names.contains(name)));
        if unresolved.is_empty() {
            return Ok(());
        }
        if unresolved.len() == before {
            return Err("`variables` refer to each other in a cycle".to_string());
        }
    }
}

fn syntax_set() -> syntect::parsing::SyntaxSet {
    USER_SYNTAX_SET
        .get()
        .cloned()
        .unwrap_or_else(two_face::syntax::extra_newlines)
}

/// Lines longer than this are not syntax highlighted: no hand-written code line
/// gets near it, and a minified one costs seconds to parse. The renderers also
/// window such lines to the viewport (`ui::line_window`).
pub(crate) const MAX_HIGHLIGHT_LINE_BYTES: usize = 4096;

/// Helper to highlight lines of code from a diff
pub struct SyntaxHighlighter {
    pub syntax_set: syntect::parsing::SyntaxSet,
    pub theme: syntect::highlighting::Theme,
    /// Background color for added lines
    pub add_bg: Color,
    /// Background color for deleted lines
    pub del_bg: Color,
    /// Markdown construct colours, resolved from `theme` once at construction.
    markdown_palette: cmark::MarkdownPalette,
}

pub(crate) struct DiffHighlightSequences {
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
    pub old_line_indices: Vec<Option<usize>>,
    pub new_line_indices: Vec<Option<usize>>,
}

impl Default for SyntaxHighlighter {
    fn default() -> Self {
        Self::new(
            EmbeddedThemeName::Base16EightiesDark,
            Color::Rgb(0, 35, 12),
            Color::Rgb(45, 0, 0),
        )
    }
}

impl SyntaxHighlighter {
    /// Create a new syntax highlighter with the given theme and diff background colors
    pub fn new(theme_name: EmbeddedThemeName, add_bg: Color, del_bg: Color) -> Self {
        let theme_set = two_face::theme::extra();
        let theme = theme_set[theme_name].clone();

        Self::with_theme(theme, add_bg, del_bg)
    }

    /// Create a new syntax highlighter with a preloaded syntect theme.
    pub fn with_theme(theme: syntect::highlighting::Theme, add_bg: Color, del_bg: Color) -> Self {
        cap_oniguruma_retry_limit();
        let syntax_set = syntax_set();
        let markdown_palette = cmark::MarkdownPalette::resolve(&theme);
        Self {
            syntax_set,
            theme,
            add_bg,
            del_bg,
            markdown_palette,
        }
    }

    /// A highlighter that resolves no syntax at all, so `highlight_file_lines`
    /// returns `None` for every path without doing any syntect work.
    ///
    /// The diff watcher uses this to parse a diff when it needs the content but not
    /// the colours. `DiffFile::compute_content_hash` runs during parsing over line
    /// text alone, and highlighting only ever assigns spans, so a diff parsed this
    /// way fingerprints identically to a highlighted one. Measured at 3.1ms against
    /// 197ms for the same 4,000-line diff.
    pub(crate) fn plain() -> Self {
        let theme = syntect::highlighting::Theme::default();
        let markdown_palette = cmark::MarkdownPalette::resolve(&theme);
        Self {
            syntax_set: syntect::parsing::SyntaxSet::new(),
            theme,
            add_bg: Color::Reset,
            del_bg: Color::Reset,
            markdown_palette,
        }
    }

    /// Highlight all lines in a file's content.
    ///
    /// Returns `None` when no syntax can be resolved for the file (by path or shebang).
    /// Otherwise returns one entry per input line:
    /// - `Some(spans)` if that line was highlighted successfully (including empty spans)
    /// - `None` if highlighting failed for that specific line
    pub fn highlight_file_lines(
        &self,
        file_path: &Path,
        lines: &[String],
    ) -> Option<HighlightedLines> {
        // Get syntax definition
        let syntax = self.get_syntax(file_path).or_else(|| {
            lines
                .first()
                .and_then(|line| self.syntax_set.find_syntax_by_first_line(line))
        })?;

        Some(self.highlight_lines_with(syntax, lines))
    }

    /// Highlight a review comment body (`\n`-separated) as Markdown, returning
    /// one entry per line. Colors come from the active syntect theme, matching
    /// code highlighting.
    ///
    /// Parsed with `pulldown-cmark` rather than syntect's Markdown grammar; see
    /// the `cmark` module for why. Fenced code blocks are still handed to
    /// syntect for their contents.
    pub(crate) fn highlight_markdown_body(&self, content: &str) -> HighlightedLines {
        cmark::highlight(self, content)
    }

    /// Run syntect line-by-line against a resolved syntax, converting to
    /// ratatui spans. Shared by file and markdown highlighting.
    fn highlight_lines_with(
        &self,
        syntax: &syntect::parsing::SyntaxReference,
        lines: &[String],
    ) -> HighlightedLines {
        use syntect::easy::HighlightLines;

        let mut highlighter = HighlightLines::new(syntax, &self.theme);

        Self::collect_line_highlights(lines, |line| {
            // syntect is superlinear in practice on minified lines. A skipped line
            // is not fed to the parser, so the state carries over from the line
            // before it, which is right for a self-contained long line.
            if line.len() > MAX_HIGHLIGHT_LINE_BYTES {
                return None;
            }
            // Highlight failures are scoped to the single line; other lines still keep highlighting.
            highlighter
                .highlight_line(&format!("{}\n", line), &self.syntax_set)
                .ok()
                .map(|ranges| {
                    let mut spans: Vec<(Style, String)> = ranges
                        .into_iter()
                        .map(|(style, text)| {
                            (Self::syntect_to_ratatui_style(style), text.to_string())
                        })
                        .collect();
                    // Strip trailing \n that syntect includes from the input.
                    // Leaving it causes ratatui to allocate an extra buffer cell,
                    // misaligning side-by-side diff columns on short (padded) lines.
                    if let Some(last) = spans.last_mut()
                        && last.1.ends_with('\n')
                    {
                        last.1.truncate(last.1.len() - 1);
                        if last.1.is_empty() {
                            spans.pop();
                        }
                    }
                    spans
                })
        })
    }

    fn collect_line_highlights<F>(lines: &[String], mut highlight_line: F) -> HighlightedLines
    where
        F: FnMut(&str) -> Option<HighlightedSpans>,
    {
        let mut result = Vec::with_capacity(lines.len());
        for line in lines {
            result.push(highlight_line(line));
        }
        result
    }

    fn highlighted_line_at(
        highlighted_lines: Option<&[Option<HighlightedSpans>]>,
        line_idx: Option<usize>,
    ) -> Option<HighlightedSpans> {
        line_idx
            .and_then(|idx| highlighted_lines.and_then(|all| all.get(idx)))
            .and_then(|line_highlight| line_highlight.as_ref().cloned())
    }

    pub(crate) fn split_diff_lines_for_highlighting(
        line_contents: &[String],
        line_origins: &[LineOrigin],
    ) -> DiffHighlightSequences {
        debug_assert_eq!(line_contents.len(), line_origins.len());

        let mut old_lines = Vec::new();
        let mut new_lines = Vec::new();
        let mut old_line_indices = Vec::with_capacity(line_origins.len());
        let mut new_line_indices = Vec::with_capacity(line_origins.len());

        for (content, origin) in line_contents.iter().zip(line_origins.iter()) {
            match origin {
                LineOrigin::Context => {
                    let old_idx = old_lines.len();
                    old_lines.push(content.clone());
                    old_line_indices.push(Some(old_idx));

                    let new_idx = new_lines.len();
                    new_lines.push(content.clone());
                    new_line_indices.push(Some(new_idx));
                }
                LineOrigin::Addition => {
                    let new_idx = new_lines.len();
                    new_lines.push(content.clone());
                    old_line_indices.push(None);
                    new_line_indices.push(Some(new_idx));
                }
                LineOrigin::Deletion => {
                    let old_idx = old_lines.len();
                    old_lines.push(content.clone());
                    old_line_indices.push(Some(old_idx));
                    new_line_indices.push(None);
                }
            }
        }

        DiffHighlightSequences {
            old_lines,
            new_lines,
            old_line_indices,
            new_line_indices,
        }
    }

    pub(crate) fn highlighted_line_for_diff_with_background(
        &self,
        old_highlighted_lines: Option<&[Option<HighlightedSpans>]>,
        new_highlighted_lines: Option<&[Option<HighlightedSpans>]>,
        old_line_idx: Option<usize>,
        new_line_idx: Option<usize>,
        origin: LineOrigin,
    ) -> Option<HighlightedSpans> {
        let spans = match origin {
            LineOrigin::Addition => Self::highlighted_line_at(new_highlighted_lines, new_line_idx),
            LineOrigin::Deletion => Self::highlighted_line_at(old_highlighted_lines, old_line_idx),
            LineOrigin::Context => Self::highlighted_line_at(new_highlighted_lines, new_line_idx),
        }?;

        Some(self.apply_diff_background(spans, origin))
    }

    /// Recompute `highlighted_spans` for every line of `hunk` in place, using
    /// this highlighter as hunks scroll into view. It reads each line's
    /// cached `content` and `origin`.
    ///
    /// Skip container-grammar files (`needs_full_file_highlight`): they need
    /// full-file content this cache doesn't hold, so keep their existing spans
    /// rather than color them out of context.
    pub(crate) fn rehighlight_hunk_in_place(&self, hunk: &mut DiffHunk, file_path: &Path) {
        if needs_full_file_highlight(file_path) {
            return;
        }

        let line_contents: Vec<String> = hunk.lines.iter().map(|l| l.content.clone()).collect();
        let line_origins: Vec<LineOrigin> = hunk.lines.iter().map(|l| l.origin).collect();
        let sequences = Self::split_diff_lines_for_highlighting(&line_contents, &line_origins);
        let old_highlighted = self.highlight_file_lines(file_path, &sequences.old_lines);
        let new_highlighted = self.highlight_file_lines(file_path, &sequences.new_lines);

        for (index, line) in hunk.lines.iter_mut().enumerate() {
            line.highlighted_spans = self.highlighted_line_for_diff_with_background(
                old_highlighted.as_deref(),
                new_highlighted.as_deref(),
                sequences.old_line_indices[index],
                sequences.new_line_indices[index],
                line.origin,
            );
        }
    }

    /// Recompute `highlighted_spans` for every hunk of `file` in place. See
    /// `rehighlight_hunk_in_place` for what this can and can't fix.
    #[cfg(test)]
    pub(crate) fn rehighlight_file_in_place(&self, file: &mut DiffFile) {
        let file_path = file.display_path().clone();
        for hunk in &mut file.hunks {
            self.rehighlight_hunk_in_place(hunk, &file_path);
        }
    }

    fn syntect_to_ratatui_style(style: syntect::highlighting::Style) -> Style {
        let fg_color = Self::syntect_color_to_ratatui(style.foreground);
        let mut ratatui_style = Style::default().fg(fg_color);

        if style
            .font_style
            .contains(syntect::highlighting::FontStyle::BOLD)
        {
            ratatui_style = ratatui_style.add_modifier(Modifier::BOLD);
        }
        if style
            .font_style
            .contains(syntect::highlighting::FontStyle::ITALIC)
        {
            ratatui_style = ratatui_style.add_modifier(Modifier::ITALIC);
        }
        if style
            .font_style
            .contains(syntect::highlighting::FontStyle::UNDERLINE)
        {
            ratatui_style = ratatui_style.add_modifier(Modifier::UNDERLINED);
        }

        ratatui_style
    }

    /// Translate syntect colors into ratatui colors.
    ///
    /// Some bat-compatible Base16 `.tmTheme` files encode ANSI palette slots as
    /// placeholder colors of the form `#0N000000`. syntect preserves those
    /// bytes literally, so we translate them here at the render boundary.
    fn syntect_color_to_ratatui(color: syntect::highlighting::Color) -> Color {
        if color.g == 0 && color.b == 0 && color.a == 0 {
            return match color.r {
                0 => Color::Black,
                1 => Color::Red,
                2 => Color::Green,
                3 => Color::Yellow,
                4 => Color::Blue,
                5 => Color::Magenta,
                6 => Color::Cyan,
                7 => Color::Gray,
                8 => Color::DarkGray,
                9 => Color::LightRed,
                10 => Color::LightGreen,
                11 => Color::LightYellow,
                12 => Color::LightBlue,
                13 => Color::LightMagenta,
                14 => Color::LightCyan,
                15 => Color::White,
                _ => Color::Rgb(color.r, color.g, color.b),
            };
        }

        Color::Rgb(color.r, color.g, color.b)
    }

    /// Map extensions not in two-face's syntax set to a known equivalent.
    fn fallback_extension(ext: &str) -> Option<&'static str> {
        match ext {
            "jsx" | "mjs" | "cjs" => Some("js"),
            "hbs" | "handlebars" | "mustache" | "ejs" | "pug" | "jade" | "njk" => Some("html"),
            "mdx" => Some("md"),
            "jsonc" | "json5" | "prisma" => Some("json"),
            "heex" => Some("rb"),
            _ => None,
        }
    }

    /// Map extension-less filenames to a known syntax extension.
    fn fallback_filename(name: &str) -> Option<&'static str> {
        match name {
            "Containerfile" => Some("sh"),
            "Justfile" | "justfile" => Some("sh"),
            _ => None,
        }
    }

    /// Resolve syntax from a file path using this lookup order:
    /// extension -> lowercase extension (when different) -> fallback extension ->
    /// filename token -> filename name -> fallback filename.
    fn get_syntax(&self, file_path: &Path) -> Option<&syntect::parsing::SyntaxReference> {
        // Try by extension first
        if let Some(ext) = file_path.extension().and_then(|e| e.to_str()) {
            if let Some(syntax) = self.syntax_set.find_syntax_by_extension(ext) {
                return Some(syntax);
            }

            let normalized = ext.to_ascii_lowercase();
            if normalized != ext
                && let Some(syntax) = self.syntax_set.find_syntax_by_extension(&normalized)
            {
                return Some(syntax);
            }

            // Try fallback mapping for extensions not in syntect's defaults
            if let Some(fallback) = Self::fallback_extension(&normalized)
                && let Some(syntax) = self.syntax_set.find_syntax_by_extension(fallback)
            {
                return Some(syntax);
            }
        }

        // Try token/name matches for extension-less files (e.g. Makefile, BUILD).
        if let Some(filename) = file_path.file_name().and_then(|f| f.to_str()) {
            if let Some(syntax) = self.syntax_set.find_syntax_by_token(filename) {
                return Some(syntax);
            }

            if let Some(syntax) = self.syntax_set.find_syntax_by_name(filename) {
                return Some(syntax);
            }

            if let Some(fallback) = Self::fallback_filename(filename)
                && let Some(syntax) = self.syntax_set.find_syntax_by_extension(fallback)
            {
                return Some(syntax);
            }
        }

        None
    }

    /// Apply diff background colors to highlighted spans based on line origin
    pub fn apply_diff_background(
        &self,
        spans: Vec<(Style, String)>,
        origin: LineOrigin,
    ) -> Vec<(Style, String)> {
        let bg_color = match origin {
            LineOrigin::Addition => self.add_bg,
            LineOrigin::Deletion => self.del_bg,
            LineOrigin::Context => return spans, // No background for context
        };

        spans
            .into_iter()
            .map(|(style, text)| (style.bg(bg_color), text))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn should_match_container_extensions_case_insensitively() {
        use super::needs_full_file_highlight;
        use std::path::Path;
        assert!(needs_full_file_highlight(Path::new("App.VUE")));
        assert!(needs_full_file_highlight(Path::new("a.vue")));
        assert!(!needs_full_file_highlight(Path::new("a.heex")));
        assert!(!needs_full_file_highlight(Path::new("a.mdx")));
    }

    use super::*;
    use crate::model::diff_types::DiffLine;

    #[test]
    fn should_skip_long_lines_and_keep_highlighting_the_following_ones() {
        // given a block comment holding a line too long to parse
        let highlighter = SyntaxHighlighter::default();
        let long = "let x = 1; ".repeat(MAX_HIGHLIGHT_LINE_BYTES / 8);
        let lines: Vec<String> = ["/* open", &long, "close */", "let y = \"s\";"]
            .into_iter()
            .map(String::from)
            .collect();
        let without_long: Vec<String> = [0, 2, 3].map(|i| lines[i].clone()).into();

        // when
        let path = Path::new("a.rs");
        let got = highlighter.highlight_file_lines(path, &lines).unwrap();
        let expected = highlighter
            .highlight_file_lines(path, &without_long)
            .unwrap();

        // then the long line is left plain, and the parser state carries over it
        assert!(got[1].is_none());
        assert_eq!(
            [&got[0], &got[2], &got[3]],
            [&expected[0], &expected[1], &expected[2]]
        );
        assert!(got[3].as_ref().unwrap().len() > 1);
        let at_cap = vec!["x".repeat(MAX_HIGHLIGHT_LINE_BYTES)];
        assert!(highlighter.highlight_file_lines(path, &at_cap).unwrap()[0].is_some());
    }

    #[test]
    fn should_add_user_syntaxes_and_warn_about_broken_ones() {
        // given a syntaxes dir with one valid grammar, one broken one, and a stray file
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Probe.sublime-syntax"),
            "%YAML 1.2\n---\nname: Probe\nscope: source.probe\nfile_extensions: [tuicrprobe]\ncontexts:\n  main:\n    - match: probe\n      scope: keyword.probe\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Broken.sublime-syntax"), "not: [a grammar").unwrap();
        std::fs::write(
            dir.path().join("BadFirstLine.sublime-syntax"),
            "%YAML 1.2\n---\nname: BadFirstLine\nscope: source.bad\nfirst_line_match: '['\ncontexts:\n  main:\n    - match: bad\n      scope: keyword.bad\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("notes.txt"), "ignored").unwrap();

        // when the set is built from it
        let (set, warnings) = build_syntax_set_with(dir.path());

        // then the valid grammar joins the embedded ones and only the broken files warn
        let set = set.unwrap();
        assert!(set.find_syntax_by_extension("tuicrprobe").is_some());
        assert!(set.find_syntax_by_extension("rs").is_some());
        assert!(set.find_syntax_by_name("BadFirstLine").is_none());
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("BadFirstLine.sublime-syntax"));
        assert!(warnings[1].contains("Broken.sublime-syntax"));
        // and an unknown-extension file no longer hits the bad regex
        assert!(set.find_syntax_by_first_line("anything").is_none());
    }

    #[test]
    fn should_name_a_nameless_user_syntax_after_its_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Nameless.sublime-syntax"),
            "%YAML 1.2\n---\nscope: source.nameless\nfile_extensions: [tuicrnameless]\ncontexts:\n  main:\n    - match: x\n      scope: keyword.x\n",
        )
        .unwrap();
        let set = build_syntax_set_with(dir.path()).0.unwrap();
        assert_eq!(
            set.find_syntax_by_extension("tuicrnameless").unwrap().name,
            "Nameless"
        );
    }

    #[test]
    fn should_reject_only_grammars_whose_variables_form_a_cycle() {
        let grammar = |variables: &str| {
            format!(
                "%YAML 1.2\n---\nname: Vars\nscope: source.vars\nfile_extensions: [tuicrvars]\nvariables:\n{variables}contexts:\n  main:\n    - match: '{{{{a}}}}'\n      scope: keyword.vars\n"
            )
        };
        let load = |variables: &str| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("Vars.sublime-syntax"), grammar(variables)).unwrap();
            build_syntax_set_with(dir.path()).1
        };

        for cyclic in [
            "  a: 'x{{a}}'\n",
            "  a: '{{b}}'\n  b: '{{c}}|y'\n  c: '{{a}}'\n",
            "  a: '{{b}}'\n  b: '{{b}}'\n",
        ] {
            let warnings = load(cyclic);
            assert_eq!(warnings.len(), 1, "{cyclic}");
            assert!(warnings[0].contains("in a cycle"), "{}", warnings[0]);
        }
        // shared and unknown references are fine
        let acyclic = "  a: '{{b}}{{c}}'\n  b: '{{c}}{{missing}}'\n  c: 'z'\n";
        assert_eq!(load(acyclic), Vec::<String>::new());
    }

    #[test]
    fn should_skip_rebuilding_when_no_user_syntaxes_exist() {
        let dir = tempfile::tempdir().unwrap();
        assert!(build_syntax_set_with(dir.path()).0.is_none());
        assert!(
            build_syntax_set_with(&dir.path().join("missing"))
                .0
                .is_none()
        );
    }

    #[test]
    fn should_apply_oniguruma_retry_limit_once() {
        unsafe extern "C" {
            fn onig_get_retry_limit_in_match() -> std::os::raw::c_ulong;
        }
        cap_oniguruma_retry_limit();
        // SAFETY: reads one C global, takes no pointers, has no preconditions.
        let limit = unsafe { onig_get_retry_limit_in_match() };
        assert_eq!(limit, ONIGURUMA_RETRY_LIMIT);
    }

    #[test]
    fn should_resolve_no_syntax_for_any_path() {
        let plain = SyntaxHighlighter::plain();
        assert!(
            plain
                .highlight_file_lines(Path::new("a.rs"), &["fn main() {}".to_string()])
                .is_none(),
            "plain highlighter must not resolve a syntax, or the probe is not cheap"
        );
    }

    #[test]
    fn should_find_syntax_for_uppercase_extension() {
        let highlighter = SyntaxHighlighter::default();
        let syntax = highlighter.get_syntax(Path::new("SRC/MAIN.RS"));
        assert!(syntax.is_some());
    }

    #[test]
    fn should_find_syntax_for_build_filename_token() {
        let highlighter = SyntaxHighlighter::default();
        let syntax = highlighter.get_syntax(Path::new("BUILD"));
        assert!(syntax.is_some());
    }

    #[test]
    fn should_highlight_each_line_independently() {
        let highlighter = SyntaxHighlighter::default();
        let lines = vec![
            "fn main() {".to_string(),
            "    let x = 42;".to_string(),
            "}".to_string(),
        ];
        let highlighted = highlighter.highlight_file_lines(Path::new("main.rs"), &lines);

        assert!(highlighted.is_some());
        let highlighted = highlighted.unwrap();
        assert_eq!(highlighted.len(), lines.len());
        assert!(highlighted.iter().all(|line| line.is_some()));
    }

    #[test]
    fn should_keep_file_highlighting_when_one_line_fails() {
        let lines = vec!["first".to_string(), "bad".to_string(), "third".to_string()];
        let highlighted = SyntaxHighlighter::collect_line_highlights(&lines, |line| {
            if line == "bad" {
                None
            } else {
                Some(vec![(Style::default(), line.to_string())])
            }
        });

        assert_eq!(highlighted.len(), lines.len());
        assert!(highlighted[0].is_some());
        assert!(highlighted[1].is_none());
        assert!(highlighted[2].is_some());
    }

    #[test]
    fn should_find_syntax_for_typescript() {
        let highlighter = SyntaxHighlighter::default();
        for ext in &["ts", "tsx", "mts", "cts", "jsx", "mjs", "cjs"] {
            let path = format!("file.{ext}");
            assert!(
                highlighter.get_syntax(Path::new(&path)).is_some(),
                "should find syntax for .{ext}"
            );
        }
    }

    #[test]
    fn should_find_syntax_for_fallback_extensions() {
        let highlighter = SyntaxHighlighter::default();
        let extensions = [
            "jsx", "mjs", "cjs", "hbs", "mustache", "ejs", "pug", "njk", "mdx", "jsonc", "json5",
            "prisma", "heex",
        ];
        for ext in &extensions {
            let path = format!("file.{ext}");
            assert!(
                highlighter.get_syntax(Path::new(&path)).is_some(),
                "should find syntax for .{ext}"
            );
        }
    }

    #[test]
    fn should_find_syntax_for_fallback_filenames() {
        let highlighter = SyntaxHighlighter::default();
        for name in &["Containerfile", "Justfile", "justfile"] {
            assert!(
                highlighter.get_syntax(Path::new(name)).is_some(),
                "should find syntax for {name}"
            );
        }
    }

    #[test]
    fn highlighted_spans_should_have_color() {
        let highlighter = SyntaxHighlighter::default();
        let lines = vec![
            "fn main() {".to_string(),
            "    let x = 42;".to_string(),
            "}".to_string(),
        ];
        let highlighted = highlighter
            .highlight_file_lines(Path::new("test.rs"), &lines)
            .unwrap();
        for (i, line) in highlighted.iter().enumerate() {
            let spans = line
                .as_ref()
                .unwrap_or_else(|| panic!("line {i} should be Some"));
            assert!(!spans.is_empty(), "line {i} should have spans");
            // At least one span should have a non-default foreground color
            let has_fg = spans.iter().any(|(style, _)| style.fg.is_some());
            assert!(has_fg, "line {i} should have foreground color: {spans:?}");
        }
    }

    #[test]
    fn should_translate_base16_placeholder_colors_to_ansi_palette() {
        let style = SyntaxHighlighter::syntect_to_ratatui_style(syntect::highlighting::Style {
            foreground: syntect::highlighting::Color {
                r: 7,
                g: 0,
                b: 0,
                a: 0,
            },
            background: syntect::highlighting::Color::BLACK,
            font_style: syntect::highlighting::FontStyle::empty(),
        });
        assert_eq!(style.fg, Some(Color::Gray));

        let bright = SyntaxHighlighter::syntect_to_ratatui_style(syntect::highlighting::Style {
            foreground: syntect::highlighting::Color {
                r: 12,
                g: 0,
                b: 0,
                a: 0,
            },
            background: syntect::highlighting::Color::BLACK,
            font_style: syntect::highlighting::FontStyle::empty(),
        });
        assert_eq!(bright.fg, Some(Color::LightBlue));
    }

    #[test]
    fn should_detect_syntax_from_shebang_when_extensionless() {
        let highlighter = SyntaxHighlighter::default();
        let lines = vec![
            "#!/usr/bin/env python".to_string(),
            "print('hello')".to_string(),
        ];

        let highlighted = highlighter.highlight_file_lines(Path::new("script"), &lines);
        assert!(highlighted.is_some());
        assert_eq!(highlighted.unwrap().len(), lines.len());
    }

    #[test]
    fn should_preserve_empty_line_highlight_results() {
        let lines = vec!["value".to_string(), "".to_string()];
        let highlighted = SyntaxHighlighter::collect_line_highlights(&lines, |line| {
            if line.is_empty() {
                Some(Vec::new())
            } else {
                Some(vec![(Style::default(), line.to_string())])
            }
        });

        assert!(matches!(highlighted[1], Some(ref spans) if spans.is_empty()));
    }

    #[test]
    fn should_not_use_weak_fallback_mappings() {
        for ext in &["toml", "hcl", "tf", "tfvars", "nix", "swift", "zig", "v"] {
            assert_eq!(SyntaxHighlighter::fallback_extension(ext), None);
        }
    }

    #[test]
    fn split_diff_lines_for_highlighting_should_build_old_and_new_sequences() {
        let contents = vec![
            "ctx".to_string(),
            "del".to_string(),
            "add".to_string(),
            "ctx2".to_string(),
        ];
        let origins = vec![
            LineOrigin::Context,
            LineOrigin::Deletion,
            LineOrigin::Addition,
            LineOrigin::Context,
        ];

        let seq = SyntaxHighlighter::split_diff_lines_for_highlighting(&contents, &origins);
        assert_eq!(seq.old_lines, vec!["ctx", "del", "ctx2"]);
        assert_eq!(seq.new_lines, vec!["ctx", "add", "ctx2"]);
        assert_eq!(seq.old_line_indices, vec![Some(0), Some(1), None, Some(2)]);
        assert_eq!(seq.new_line_indices, vec![Some(0), None, Some(1), Some(2)]);
    }

    #[test]
    fn highlighted_line_for_diff_with_background_should_handle_none_per_line() {
        let highlighter = SyntaxHighlighter::default();
        let old_lines = vec![None];
        let new_lines = vec![None];
        let highlighted = highlighter.highlighted_line_for_diff_with_background(
            Some(&old_lines),
            Some(&new_lines),
            Some(0),
            Some(0),
            LineOrigin::Addition,
        );
        assert!(highlighted.is_none());
    }

    #[test]
    fn highlighted_line_for_diff_with_background_should_apply_background_on_success() {
        let highlighter = SyntaxHighlighter::default();
        let old_lines = vec![Some(vec![(Style::default(), "old".to_string())])];
        let new_lines = vec![Some(vec![(Style::default(), "new".to_string())])];

        let deletion = highlighter.highlighted_line_for_diff_with_background(
            Some(&old_lines),
            Some(&new_lines),
            Some(0),
            Some(0),
            LineOrigin::Deletion,
        );
        let addition = highlighter.highlighted_line_for_diff_with_background(
            Some(&old_lines),
            Some(&new_lines),
            Some(0),
            Some(0),
            LineOrigin::Addition,
        );
        let context = highlighter.highlighted_line_for_diff_with_background(
            Some(&old_lines),
            Some(&new_lines),
            Some(0),
            Some(0),
            LineOrigin::Context,
        );

        let deletion = deletion.unwrap();
        assert_eq!(deletion.len(), 1);
        assert_eq!(deletion[0].0.bg, Some(highlighter.del_bg));
        assert_eq!(deletion[0].1, "old");

        let addition = addition.unwrap();
        assert_eq!(addition.len(), 1);
        assert_eq!(addition[0].0.bg, Some(highlighter.add_bg));
        assert_eq!(addition[0].1, "new");

        let context = context.unwrap();
        assert_eq!(context.len(), 1);
        assert_eq!(context[0].0.bg, None);
        assert_eq!(context[0].1, "new");
    }

    #[test]
    fn should_not_include_trailing_newline_in_highlighted_spans() {
        // given - syntect requires a trailing \n for highlight_line, but the
        // resulting spans must not include it. A leaked \n occupies an extra
        // buffer cell in ratatui, misaligning side-by-side diff columns on
        // short (padded) lines while truncated lines stay correct.
        let highlighter = SyntaxHighlighter::default();
        let lines = vec![
            "fn main() {".to_string(),
            "    let x = 42;".to_string(),
            "}".to_string(),
        ];

        // when
        let highlighted = highlighter
            .highlight_file_lines(Path::new("test.rs"), &lines)
            .unwrap();

        // then
        for (i, line) in highlighted.iter().enumerate() {
            let spans = line.as_ref().unwrap();
            let full_text: String = spans.iter().map(|(_, t)| t.as_str()).collect();
            assert!(
                !full_text.contains('\n'),
                "line {i} spans should not contain newline, got: {full_text:?}"
            );
        }
    }

    #[test]
    fn rehighlight_hunk_in_place_updates_bg_when_highlighter_changes() {
        let old_highlighter = SyntaxHighlighter::new(
            EmbeddedThemeName::Base16EightiesDark,
            Color::Red,
            Color::Blue,
        );
        let new_highlighter = SyntaxHighlighter::new(
            EmbeddedThemeName::Base16EightiesDark,
            Color::Green,
            Color::Magenta,
        );

        let mut hunk = DiffHunk {
            header: "@@ -1,1 +1,1 @@".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Addition,
                content: "let x = 1;".to_string(),
                old_lineno: None,
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 1,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        };

        old_highlighter.rehighlight_hunk_in_place(&mut hunk, Path::new("test.rs"));
        let baked_bg = hunk.lines[0]
            .highlighted_spans
            .as_ref()
            .expect("should be highlighted")[0]
            .0
            .bg;
        assert_eq!(baked_bg, Some(Color::Red));

        // Simulate a theme swap: rehighlight in place with a different
        // highlighter, without touching `content`/`origin`.
        new_highlighter.rehighlight_hunk_in_place(&mut hunk, Path::new("test.rs"));
        let updated_bg = hunk.lines[0]
            .highlighted_spans
            .as_ref()
            .expect("should still be highlighted")[0]
            .0
            .bg;
        assert_eq!(updated_bg, Some(Color::Green));
    }

    #[test]
    fn rehighlight_hunk_in_place_skips_container_grammar_files() {
        let highlighter = SyntaxHighlighter::new(
            EmbeddedThemeName::Base16EightiesDark,
            Color::Red,
            Color::Blue,
        );
        let mut hunk = DiffHunk {
            header: "@@ -1,1 +1,1 @@".to_string(),
            lines: vec![DiffLine {
                origin: LineOrigin::Addition,
                content: "<script>let x = 1;</script>".to_string(),
                old_lineno: None,
                new_lineno: Some(1),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
            old_start: 1,
            old_count: 0,
            new_start: 1,
            new_count: 1,
        };

        highlighter.rehighlight_hunk_in_place(&mut hunk, Path::new("App.vue"));

        assert!(
            hunk.lines[0].highlighted_spans.is_none(),
            "container-grammar files need full-file context this recipe doesn't have, \
             so they should be left untouched rather than highlighted out of context"
        );
    }

    #[test]
    fn rehighlight_file_in_place_covers_every_hunk() {
        let highlighter = SyntaxHighlighter::new(
            EmbeddedThemeName::Base16EightiesDark,
            Color::Red,
            Color::Blue,
        );
        let mut file = DiffFile {
            is_unavailable: false,
            old_path: None,
            new_path: Some(std::path::PathBuf::from("test.rs")),
            status: crate::model::diff_types::FileStatus::Modified,
            hunks: vec![
                DiffHunk {
                    header: "@@ -1,1 +1,1 @@".to_string(),
                    lines: vec![DiffLine {
                        origin: LineOrigin::Addition,
                        content: "let a = 1;".to_string(),
                        old_lineno: None,
                        new_lineno: Some(1),
                        raw_content: None,
                        highlighted_spans: None,
                        stage: None,
                    }],
                    old_start: 1,
                    old_count: 0,
                    new_start: 1,
                    new_count: 1,
                },
                DiffHunk {
                    header: "@@ -10,1 +10,1 @@".to_string(),
                    lines: vec![DiffLine {
                        origin: LineOrigin::Deletion,
                        content: "let b = 2;".to_string(),
                        old_lineno: Some(10),
                        new_lineno: None,
                        raw_content: None,
                        highlighted_spans: None,
                        stage: None,
                    }],
                    old_start: 10,
                    old_count: 1,
                    new_start: 10,
                    new_count: 0,
                },
            ],
            is_binary: false,
            is_too_large: false,
            is_commit_message: false,
            content_hash: 0,
        };

        highlighter.rehighlight_file_in_place(&mut file);

        assert_eq!(
            file.hunks[0].lines[0].highlighted_spans.as_ref().unwrap()[0]
                .0
                .bg,
            Some(Color::Red)
        );
        assert_eq!(
            file.hunks[1].lines[0].highlighted_spans.as_ref().unwrap()[0]
                .0
                .bg,
            Some(Color::Blue)
        );
    }
}
