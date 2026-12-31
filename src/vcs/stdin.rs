use std::path::{Path, PathBuf};

use crate::error::{Result, TuicrError};
use crate::model::{DiffFile, DiffLine, FilePatch, FileStatus};
use crate::syntax::SyntaxHighlighter;

use super::diff_parser::parse_file_patches;
use super::traits::{VcsBackend, VcsInfo, VcsType, WorkingCopyModel};

/// Backend for a unified diff piped in on stdin (`pager.diff = tuicr`).
pub struct StdinBackend {
    info: VcsInfo,
    diff_text: String,
}

impl StdinBackend {
    pub fn new(diff_text: String) -> Result<Self> {
        if split_git_diff(&diff_text).is_empty() {
            return Err(TuicrError::NoChanges);
        }
        let hash = crate::hash::fnv1a_64(strip_ansi(&diff_text).as_bytes());
        let info = VcsInfo {
            root_path: repo_root()?,
            head_commit: format!("{hash:016x}"),
            branch_name: None,
            vcs_type: VcsType::File,
        };
        Ok(Self { info, diff_text })
    }
}

/// Repo root, so `git diff | tuicr --stdin` works from a subdirectory.
fn repo_root() -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&cwd)
        .output();
    match output {
        Ok(o) if o.status.success() => {
            let root = super::path_from_line_output(&o.stdout);
            Ok(if root.as_os_str().is_empty() {
                cwd
            } else {
                root
            })
        }
        _ => Ok(cwd),
    }
}

impl VcsBackend for StdinBackend {
    fn info(&self) -> &VcsInfo {
        &self.info
    }

    fn working_copy_model(&self) -> WorkingCopyModel {
        WorkingCopyModel::Snapshot
    }

    fn get_working_tree_diff(&self, _highlighter: &SyntaxHighlighter) -> Result<Vec<DiffFile>> {
        parse_file_patches(split_git_diff(&self.diff_text))
    }

    fn fetch_context_lines(
        &self,
        _file_path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
        _start_line: u32,
        _end_line: u32,
    ) -> Result<Vec<DiffLine>> {
        Ok(Vec::new())
    }

    fn file_line_count(
        &self,
        _file_path: &Path,
        _file_status: FileStatus,
        _ref_commit: Option<&str>,
    ) -> Result<u32> {
        Ok(0)
    }
}

/// Git colours pager output, so drop ANSI CSI sequences before parsing.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Split `git diff` output into one `FilePatch` per `diff --git` chunk.
pub(crate) fn split_git_diff(text: &str) -> Vec<FilePatch> {
    let text = strip_ansi(text);
    let mut chunks: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            chunks.push(String::new());
        }
        if let Some(chunk) = chunks.last_mut() {
            chunk.push_str(line);
            chunk.push('\n');
        }
    }
    chunks.iter().filter_map(|c| parse_chunk(c)).collect()
}

/// Decode a path as Git prints it. Git quotes neither leading nor trailing
/// spaces, so they belong to the name.
fn unquote_git_path(raw: &str) -> PathBuf {
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return PathBuf::from(raw);
    };

    let mut bytes = Vec::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('"') => bytes.push(b'"'),
            Some('\\') => bytes.push(b'\\'),
            Some('a') => bytes.push(0x07),
            Some('b') => bytes.push(0x08),
            Some('f') => bytes.push(0x0c),
            Some('n') => bytes.push(b'\n'),
            Some('r') => bytes.push(b'\r'),
            Some('t') => bytes.push(b'\t'),
            Some('v') => bytes.push(0x0b),
            Some(d) if d.is_ascii_digit() && d < '8' => {
                let mut oct = String::from(d);
                for _ in 0..2 {
                    if let Some(&next) = chars.peek() {
                        if next.is_ascii_digit() && next < '8' {
                            oct.push(next);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
                if let Ok(val) = u8::from_str_radix(&oct, 8) {
                    bytes.push(val);
                }
            }
            Some(other) => {
                let mut buf = [0u8; 4];
                bytes.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
            None => bytes.push(b'\\'),
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn is_vcs_prefix(prefix: &str) -> bool {
    matches!(prefix, "a" | "b" | "i" | "w" | "c" | "o")
}

fn strip_vcs_prefix(path: PathBuf) -> PathBuf {
    let mut components = path.components();
    let has_prefix = components
        .next()
        .and_then(|first| first.as_os_str().to_str())
        .is_some_and(is_vcs_prefix);
    let rest = components.as_path();
    if has_prefix && !rest.as_os_str().is_empty() {
        return rest.to_path_buf();
    }
    path
}

fn parse_header_path(raw: &str, strip_prefix: bool) -> Option<PathBuf> {
    let unquoted = unquote_git_path(raw);
    if unquoted == Path::new("/dev/null") {
        return None;
    }
    Some(if strip_prefix {
        strip_vcs_prefix(unquoted)
    } else {
        unquoted
    })
}

/// Parse the path of a `---` or `+++` line. Git ends the line with a tab when
/// the name holds a space, and quotes a name that holds a tab itself.
fn parse_file_line_path(raw: &str, strip_prefix: bool) -> Option<PathBuf> {
    let path = raw.split_once('\t').map_or(raw, |(path, _)| path);
    parse_header_path(path, strip_prefix)
}

fn take_git_header_token<'a>(input: &mut &'a str) -> Option<&'a str> {
    let s = *input;
    if s.is_empty() {
        return None;
    }
    if let Some(after_open) = s.strip_prefix('"') {
        let mut escaped = false;
        for (idx, ch) in after_open.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                let end = 1 + idx + ch.len_utf8();
                let token = &s[..end];
                *input = &s[end..];
                return Some(token);
            }
        }
        None
    } else if let Some(idx) = s.find(' ') {
        let token = &s[..idx];
        *input = &s[idx..];
        Some(token)
    } else {
        *input = "";
        Some(s)
    }
}

/// Git does not quote ordinary spaces in an unquoted `diff --git` header.
/// Without `--no-prefix`, both sides share the same path tail after their
/// VCS prefixes; with `--no-prefix` the two sides are identical strings.
fn split_equal_header_sides(rest: &str) -> Option<(&str, &str)> {
    let bytes = rest.as_bytes();
    if bytes.len() % 2 != 1 {
        return None;
    }
    let middle = bytes.len() / 2;
    if bytes[middle] != b' ' {
        return None;
    }
    let (left, right) = rest.split_at(middle);
    let right = &right[1..];
    (left == right).then_some((left, right))
}

fn split_known_prefix_pair(rest: &str) -> Option<(&str, &str)> {
    let (prefix_a, _) = rest.split_once('/')?;
    if !is_vcs_prefix(prefix_a) {
        return None;
    }
    for (idx, ch) in rest.char_indices() {
        if ch != ' ' {
            continue;
        }
        let left = &rest[..idx];
        let right = &rest[idx + 1..];
        let Some((prefix_b, _)) = right.split_once('/') else {
            continue;
        };
        if !is_vcs_prefix(prefix_b) {
            continue;
        }
        let Some(left_rest) = left
            .strip_prefix(prefix_a)
            .and_then(|s| s.strip_prefix('/'))
        else {
            continue;
        };
        let Some(right_rest) = right
            .strip_prefix(prefix_b)
            .and_then(|s| s.strip_prefix('/'))
        else {
            continue;
        };
        if !left_rest.is_empty() && left_rest == right_rest {
            return Some((left, right));
        }
    }
    None
}

fn parse_header_tokens(rest: &str) -> Option<(PathBuf, PathBuf)> {
    let mut input = rest;
    let first = take_git_header_token(&mut input)?;
    input = input.trim_start();
    let second = take_git_header_token(&mut input)?;
    Some((unquote_git_path(first), unquote_git_path(second)))
}

fn parse_diff_git_header(line: &str) -> Option<(PathBuf, PathBuf)> {
    let rest = line.strip_prefix("diff --git ")?;
    if rest.starts_with('"') {
        return parse_header_tokens(rest);
    }
    if let Some((left, right)) = split_equal_header_sides(rest) {
        return Some((unquote_git_path(left), unquote_git_path(right)));
    }
    if let Some((left, right)) = split_known_prefix_pair(rest) {
        return Some((unquote_git_path(left), unquote_git_path(right)));
    }
    parse_header_tokens(rest)
}

fn parse_binary_files_paths(
    rest: &str,
    strip_prefix: bool,
) -> Option<(Option<PathBuf>, Option<PathBuf>)> {
    let paths_part = rest.strip_suffix(" differ")?;
    let sep = " and ";
    let mut search_from = 0;

    while let Some(rel_idx) = paths_part[search_from..].find(sep) {
        let idx = search_from + rel_idx;
        let right = &paths_part[idx + sep.len()..];
        if right.starts_with("/dev/null")
            || right.starts_with('"')
            || ["a/", "b/", "i/", "w/", "c/", "o/"]
                .iter()
                .any(|p| right.starts_with(p))
        {
            let left = &paths_part[..idx];
            return Some((
                parse_header_path(left, strip_prefix),
                parse_header_path(right, strip_prefix),
            ));
        }
        search_from = idx + sep.len();
    }

    None
}

fn parse_chunk(chunk: &str) -> Option<FilePatch> {
    let mut lines = chunk.lines();
    let first = lines.next()?;
    if !first.starts_with("diff --git ") {
        return None;
    }

    let header_paths = parse_diff_git_header(first);
    let strip_prefix = header_paths
        .as_ref()
        .is_some_and(|(old_path, new_path)| old_path != new_path);
    let header_paths = header_paths.map(|(old_path, new_path)| {
        if strip_prefix {
            (strip_vcs_prefix(old_path), strip_vcs_prefix(new_path))
        } else {
            (old_path, new_path)
        }
    });

    let mut old: Option<PathBuf> = None;
    let mut new: Option<PathBuf> = None;

    let mut status = FileStatus::Modified;
    let mut binary = false;
    let mut binary_paths: Option<(Option<PathBuf>, Option<PathBuf>)> = None;
    let mut explicit_rename_paths = false;

    for line in lines {
        if line.starts_with("@@") {
            break;
        }
        if let Some(p) = line.strip_prefix("--- ") {
            if !explicit_rename_paths {
                old = parse_file_line_path(p, strip_prefix);
            }
        } else if let Some(p) = line.strip_prefix("+++ ") {
            if !explicit_rename_paths {
                new = parse_file_line_path(p, strip_prefix);
            }
        } else if line.starts_with("new file mode") {
            status = FileStatus::Added;
        } else if line.starts_with("deleted file mode") {
            status = FileStatus::Deleted;
        } else if let Some(p) = line.strip_prefix("rename from ") {
            status = FileStatus::Renamed;
            old = Some(unquote_git_path(p));
            explicit_rename_paths = true;
        } else if let Some(p) = line.strip_prefix("rename to ") {
            new = Some(unquote_git_path(p));
        } else if let Some(p) = line.strip_prefix("copy from ") {
            status = FileStatus::Copied;
            old = Some(unquote_git_path(p));
            explicit_rename_paths = true;
        } else if let Some(p) = line.strip_prefix("copy to ") {
            new = Some(unquote_git_path(p));
        } else if line.starts_with("GIT binary patch") {
            binary = true;
        } else if let Some(rest) = line.strip_prefix("Binary files ") {
            binary = true;
            binary_paths = parse_binary_files_paths(rest, strip_prefix);
        }
    }

    // A header naming one file twice has a single reading. The `Binary files`
    // line does not when the name itself holds ` and b/`, so it only decides
    // for a header that could not be paired.
    let header_is_paired = header_paths
        .as_ref()
        .is_some_and(|(old_path, new_path)| old_path == new_path);
    if !header_is_paired && let Some((bin_old, bin_new)) = binary_paths {
        old = old.or(bin_old);
        new = new.or(bin_new);
    }

    if (old.is_none() || new.is_none())
        && let Some((hdr_old, hdr_new)) = header_paths
    {
        old = old.or(Some(hdr_old));
        new = new.or(Some(hdr_new));
    }

    let (old_path, new_path) = match status {
        FileStatus::Added => (None, new.or(old)),
        FileStatus::Deleted => (old.or(new), None),
        _ => (old.clone().or_else(|| new.clone()), new.or(old)),
    };
    let mut patch = FilePatch::new(old_path, new_path, status, chunk);
    patch.is_binary = binary;
    Some(patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 111..222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,2 +1,2 @@
 keep
-old
+new
diff --git a/b.txt b/b.txt
new file mode 100644
index 0000000..333
--- /dev/null
+++ b/b.txt
@@ -0,0 +1 @@
+hello
";

    #[test]
    fn should_report_a_snapshot_for_a_piped_diff() {
        let backend = StdinBackend::new(SAMPLE.to_string()).unwrap();

        assert_eq!(backend.working_copy_model(), WorkingCopyModel::Snapshot);
        crate::vcs::traits::assert_revision_drafts_unsupported(&backend);
    }

    #[test]
    fn splits_modified_and_added_files() {
        let patches = split_git_diff(SAMPLE);
        assert_eq!(patches.len(), 2);
        assert!(matches!(patches[0].status, FileStatus::Modified));
        assert_eq!(patches[0].new_path.as_deref(), Some(Path::new("src/a.rs")));
        assert!(matches!(patches[1].status, FileStatus::Added));
        assert!(patches[1].old_path.is_none());
    }

    #[test]
    fn strips_ansi_colour_codes() {
        let coloured = "\x1b[1mdiff --git a/x b/x\x1b[m\n\x1b[36m@@ -1 +1 @@\x1b[m\n-a\n+b\n";
        assert_eq!(split_git_diff(coloured).len(), 1);
    }

    #[test]
    fn sample_parses_into_diff_files() {
        let backend = StdinBackend::new(SAMPLE.to_string()).unwrap();
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].hunks[0].lines.len(), 3);
    }

    #[test]
    fn detects_deleted_and_renamed_files() {
        let text = "\
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/old.rs b/new.rs
similarity index 90%
rename from old.rs
rename to new.rs
";
        let patches = split_git_diff(text);
        assert!(matches!(patches[0].status, FileStatus::Deleted));
        assert!(patches[0].new_path.is_none());
        assert!(matches!(patches[1].status, FileStatus::Renamed));
        assert_eq!(patches[1].old_path.as_deref(), Some(Path::new("old.rs")));
        assert_eq!(patches[1].new_path.as_deref(), Some(Path::new("new.rs")));
    }

    #[test]
    fn colour_codes_do_not_change_session_identity() {
        let plain = StdinBackend::new(SAMPLE.to_string()).unwrap();
        let coloured = StdinBackend::new(format!("\x1b[1m{SAMPLE}\x1b[m")).unwrap();
        assert_eq!(plain.info().head_commit, coloured.info().head_commit);
    }

    #[test]
    fn keeps_no_prefix_paths_that_start_with_vcs_prefix_letters() {
        let diff = "\
diff --git a/config.txt a/config.txt
index 1111111..2222222 100644
--- a/config.txt
+++ a/config.txt
@@ -1 +1 @@
-old
+new
diff --git b/readme.md b/readme.md
index 1111111..2222222 100644
--- b/readme.md
+++ b/readme.md
@@ -1 +1 @@
-old
+new
diff --git a/img.bin a/img.bin
index 1111111..2222222 100644
Binary files a/img.bin and a/img.bin differ
diff --git a/a/nested.txt b/a/nested.txt
index 1111111..2222222 100644
--- a/a/nested.txt
+++ b/a/nested.txt
@@ -1 +1 @@
-old
+new
diff --git a/rock and roll.txt a/rock and roll.txt
index 1111111..2222222 100644
--- a/rock and roll.txt
+++ a/rock and roll.txt
@@ -1 +1 @@
-old
+new
diff --git a/sp ace.bin a/sp ace.bin
index 1111111..2222222 100644
Binary files a/sp ace.bin and a/sp ace.bin differ
diff --git a/a/mode only.sh b/a/mode only.sh
old mode 100644
new mode 100755
";
        let patches = split_git_diff(diff);
        assert_eq!(patches.len(), 7);
        for (patch, expected) in patches.iter().zip([
            "a/config.txt",
            "b/readme.md",
            "a/img.bin",
            "a/nested.txt",
            "a/rock and roll.txt",
            "a/sp ace.bin",
            "a/mode only.sh",
        ]) {
            assert_eq!(patch.old_path.as_deref(), Some(Path::new(expected)));
            assert_eq!(patch.new_path.as_deref(), Some(Path::new(expected)));
        }
    }

    #[test]
    fn keeps_no_prefix_paths_for_all_git_prefix_letters() {
        for prefix in ["c", "i", "o", "w"] {
            let diff = format!(
                "diff --git {prefix}/notes.txt {prefix}/notes.txt\n\
                 --- {prefix}/notes.txt\n\
                 +++ {prefix}/notes.txt\n\
                 @@ -1 +1 @@\n\
                 -old\n\
                 +new\n"
            );
            let patches = split_git_diff(&diff);
            assert_eq!(patches.len(), 1);
            let expected = format!("{prefix}/notes.txt");
            assert_eq!(patches[0].new_path.as_deref(), Some(Path::new(&expected)));
        }
    }

    #[test]
    fn keeps_no_prefix_rename_and_copy_paths_under_prefix_dirs() {
        let diff = "\
diff --git a/old.txt b/new.txt
similarity index 92%
rename from a/old.txt
rename to b/new.txt
index 1111111..2222222 100644
--- a/old.txt
+++ b/new.txt
@@ -1 +1 @@
-old
+new
diff --git a/a/old.txt b/b/new.txt
similarity index 92%
rename from a/old.txt
rename to b/new.txt
index 1111111..2222222 100644
--- a/a/old.txt
+++ b/b/new.txt
@@ -1 +1 @@
-old
+new
diff --git a/a/src.txt b/b/dst.txt
similarity index 100%
copy from a/src.txt
copy to b/dst.txt
";
        let patches = split_git_diff(diff);
        assert_eq!(patches.len(), 3);
        assert_eq!(patches[0].old_path.as_deref(), Some(Path::new("a/old.txt")));
        assert_eq!(patches[0].new_path.as_deref(), Some(Path::new("b/new.txt")));
        assert_eq!(patches[1].old_path.as_deref(), Some(Path::new("a/old.txt")));
        assert_eq!(patches[1].new_path.as_deref(), Some(Path::new("b/new.txt")));
        assert!(matches!(patches[2].status, FileStatus::Copied));
        assert_eq!(patches[2].old_path.as_deref(), Some(Path::new("a/src.txt")));
        assert_eq!(patches[2].new_path.as_deref(), Some(Path::new("b/dst.txt")));
    }

    #[test]
    fn parses_quoted_paths_and_paths_containing_b_slash() {
        let text = "\
diff --git \"a/dir b/file\\tname.txt\" \"b/dir b/file\\tname.txt\"
--- \"a/dir b/file\\tname.txt\"
+++ \"b/dir b/file\\tname.txt\"
@@ -1 +1 @@
-old
+new
";
        let patches = split_git_diff(text);
        assert_eq!(patches.len(), 1);
        assert_eq!(
            patches[0].new_path.as_deref(),
            Some(Path::new("dir b/file\tname.txt"))
        );
    }

    #[test]
    fn backend_handles_mode_only_empty_binary_and_no_prefix_paths() {
        let diff = "\
diff --git a/mode_only.sh b/mode_only.sh
old mode 100644
new mode 100755
diff --git a/empty_new.txt b/empty_new.txt
new file mode 100644
index 0000000..e69de29
diff --git a/empty_gone.txt b/empty_gone.txt
deleted file mode 100644
index e69de29..0000000
diff --git a/img.png b/img.png
new file mode 100644
index 0000000..1111111
Binary files /dev/null and b/img.png differ
diff --git a/rock and roll.png b/rock and roll.png
index 1111111..2222222 100644
Binary files a/rock and roll.png and b/rock and roll.png differ
diff --git t/foo.sh t/foo.sh
index 1111111..2222222 100644
--- t/foo.sh
+++ t/foo.sh
@@ -1 +1 @@
-a
+b
";
        let backend = StdinBackend::new(diff.to_string()).unwrap();
        let files = backend
            .get_working_tree_diff(&SyntaxHighlighter::default())
            .unwrap();

        assert_eq!(files.len(), 6);
        assert_eq!(
            files[0].old_path.as_deref(),
            Some(Path::new("mode_only.sh"))
        );
        assert_eq!(
            files[0].new_path.as_deref(),
            Some(Path::new("mode_only.sh"))
        );

        assert_eq!(files[1].old_path, None);
        assert_eq!(
            files[1].new_path.as_deref(),
            Some(Path::new("empty_new.txt"))
        );

        assert_eq!(
            files[2].old_path.as_deref(),
            Some(Path::new("empty_gone.txt"))
        );
        assert_eq!(files[2].new_path, None);

        assert_eq!(files[3].old_path, None);
        assert_eq!(files[3].new_path.as_deref(), Some(Path::new("img.png")));

        assert_eq!(
            files[4].old_path.as_deref(),
            Some(Path::new("rock and roll.png"))
        );
        assert_eq!(
            files[4].new_path.as_deref(),
            Some(Path::new("rock and roll.png"))
        );

        assert_eq!(files[5].old_path.as_deref(), Some(Path::new("t/foo.sh")));
        assert_eq!(files[5].new_path.as_deref(), Some(Path::new("t/foo.sh")));
    }

    fn paths(diff: &str) -> Vec<(Option<PathBuf>, Option<PathBuf>)> {
        split_git_diff(diff)
            .into_iter()
            .map(|patch| (patch.old_path, patch.new_path))
            .collect()
    }

    fn same(name: &str) -> (Option<PathBuf>, Option<PathBuf>) {
        (Some(name.into()), Some(name.into()))
    }

    #[cfg(unix)]
    #[test]
    fn strips_prefixes_from_paths_that_are_not_utf8() {
        use std::os::unix::ffi::OsStrExt;

        let diff = r#"diff --git "a/d/\377.txt" "b/d/\377.txt"
--- "a/d/\377.txt"
+++ "b/d/\377.txt"
@@ -1 +1 @@
-old
+new
diff --git "a/\377.bin" "b/\377.bin"
Binary files "a/\377.bin" and "b/\377.bin" differ
"#;
        let path = |bytes| Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)));

        assert_eq!(
            paths(diff),
            [
                (path(b"d/\xff.txt"), path(b"d/\xff.txt")),
                (path(b"\xff.bin"), path(b"\xff.bin")),
            ]
        );
    }

    #[test]
    fn keeps_leading_and_trailing_spaces_of_names() {
        let diff = "diff --git a/trail  b/trail \n--- a/trail \t\n+++ b/trail \t\n@@ -1 +1 @@\n-old\n+new\n\
                    diff --git a/mode  b/mode \nold mode 100644\nnew mode 100755\n\
                    diff --git  lead   lead \n---  lead \t\n+++  lead \t\n@@ -1 +1 @@\n-old\n+new\n\
                    diff --git a/ from b/to \nsimilarity index 100%\nrename from  from\nrename to to \n";

        assert_eq!(
            paths(diff),
            [
                same("trail "),
                same("mode "),
                same(" lead "),
                (Some(" from".into()), Some("to ".into())),
            ]
        );
    }

    #[test]
    fn reads_binary_paths_that_contain_the_separator() {
        let name = "plan and b/note.bin";
        let diff = format!(
            "diff --git a/{name} b/{name}\nindex 1..2 100644\nBinary files a/{name} and b/{name} differ\n\
             diff --git a/{name} b/{name}\nnew file mode 100644\nBinary files /dev/null and b/{name} differ\n\
             diff --git a/{name} b/{name}\ndeleted file mode 100644\nBinary files a/{name} and /dev/null differ\n"
        );

        assert_eq!(
            paths(&diff),
            [
                same(name),
                (None, Some(name.into())),
                (Some(name.into()), None)
            ]
        );
    }
}
