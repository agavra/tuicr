use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

/// What a changed file is for, read from its path: a guide groups each
/// section's files by it, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileKind {
    Code,
    Docs,
    Test,
    Generated,
}

impl FileKind {
    pub fn label(self) -> &'static str {
        match self {
            FileKind::Code => "Code",
            FileKind::Docs => "Docs",
            FileKind::Test => "Tests",
            FileKind::Generated => "Generated",
        }
    }

    /// The mark beside a file of this kind: a Nerd Font icon, or a short
    /// word for fonts without one.
    pub fn mark(self, nerd_font: bool) -> Option<&'static str> {
        match (self, nerd_font) {
            (FileKind::Code, _) => None,
            (FileKind::Docs, true) => Some("\u{f0f6}"),
            (FileKind::Test, true) => Some("\u{f0c3}"),
            (FileKind::Generated, true) => Some("\u{f013}"),
            (FileKind::Docs, false) => Some("docs"),
            (FileKind::Test, false) => Some("test"),
            (FileKind::Generated, false) => Some("generated"),
        }
    }
}

const TEST_DIRS: [&str; 11] = [
    "__tests__",
    "__snapshots__",
    "__fixtures__",
    "__mocks__",
    "test",
    "tests",
    "spec",
    "e2e",
    "fixtures",
    "testdata",
    "testfixtures",
];

const DOC_DIRS: [&str; 3] = ["docs", "doc", "documentation"];

const SOURCE_EXT: &str = "(?:[cm]?[jt]sx?|rb|py|go|rs|java|kts?|swift|cs|fs|ex|exs|php|scala|dart|groovy|clj[cs]?|lua|erl|hs|ml|jl|r|c|cc|cpp|h|hpp|m|mm|vue|svelte)";

static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^[^.].*\.(?:test|spec|cy|e2e|test-d)\.{SOURCE_EXT}$|^.+_test\.{SOURCE_EXT}$|^[^.].*\.stories\.[^/]+$|^test_.+\.py$|^(?:conftest|tests)\.py$|^.+\.snap$"
    ))
    .expect("test file pattern")
});

static XCTEST_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\w+Tests?\.(?:swift|m|mm|kt|java|cs)$").expect("xctest file pattern")
});

static DOTTED_TEST_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^.+\.(?:Unit)?Tests$").expect("dotted test dir pattern"));

static XCTEST_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\w+Tests$").expect("xctest dir pattern"));

static SRC_TEST_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][A-Za-z0-9]*Test$").expect("src test dir pattern"));

static DOC_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\.(?:md|mdx|markdown|rst|adoc)$|^(?:readme|changelog|changes|history|license|licence|copying|notice|contributing|authors|code_of_conduct|security|support)(?:\.[^/]*)?$|^(?:license|licence)-[^/]+$",
    )
    .expect("doc file pattern")
});

/// Classifies a path as test, docs or code. Generated files are decided by
/// the repository's attributes, not the path.
pub fn classify_path(path: &Path) -> FileKind {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let Some((name, dirs)) = parts.split_last() else {
        return FileKind::Code;
    };
    let test_dir = dirs.iter().enumerate().any(|(i, dir)| {
        TEST_DIRS.contains(&dir.to_lowercase().as_str())
            || DOTTED_TEST_DIR.is_match(dir)
            || XCTEST_DIR.is_match(dir)
            || (i > 0 && dirs[i - 1] == "src" && SRC_TEST_DIR.is_match(dir))
    });
    if test_dir || TEST_FILE.is_match(name) || XCTEST_FILE.is_match(name) {
        return FileKind::Test;
    }
    let doc_dir = dirs
        .iter()
        .any(|dir| DOC_DIRS.contains(&dir.to_lowercase().as_str()));
    if doc_dir || DOC_FILE.is_match(name) {
        return FileKind::Docs;
    }
    FileKind::Code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(path: &str) -> FileKind {
        classify_path(Path::new(path))
    }

    #[test]
    fn should_classify_test_files_by_name_and_folder() {
        for path in [
            "src/app.test.ts",
            "pkg/server_test.go",
            "tests/cli.rs",
            "e2e/scenarios/guide/run.py",
            "test_utils.py",
            "ui/__snapshots__/view.snap",
            "Rider/Tests/RiderTests/RideLoadingTests.swift",
            "GettTests/RiderCore/RideLoadingSnapshotTests.swift",
            "DriverBoxTests/Swift/Features/__Snapshots__/AirportZone/base.png",
            "DriverBoxTests/AirportZoneServiceMock.swift",
            "src/integrationTest/Foo.kt",
            "Billing.UnitTests/Invoice.cs",
            "components/Button.stories.tsx",
        ] {
            assert_eq!(kind(path), FileKind::Test, "{path}");
        }
    }

    #[test]
    fn should_classify_docs_by_extension_name_and_folder() {
        for path in [
            "README.md",
            "GLOSSARY.md",
            "docs/guide/intro.txt",
            "CHANGELOG",
            "LICENSE-MIT",
            "book/chapter.rst",
        ] {
            assert_eq!(kind(path), FileKind::Docs, "{path}");
        }
    }

    #[test]
    fn should_leave_source_files_as_code() {
        for path in [
            "src/main.rs",
            "Rider/Sources/RideDetails/RideLoadingView.swift",
            "src/contest.rs",
            ".test.ts",
            "Package.swift",
        ] {
            assert_eq!(kind(path), FileKind::Code, "{path}");
        }
    }

    #[test]
    fn should_prefer_test_over_docs() {
        assert_eq!(kind("tests/README.md"), FileKind::Test);
    }
}
