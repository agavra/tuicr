use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// An ordered walkthrough of a diff: sections of related files, each with an
/// overview, read in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewGuide {
    pub title: String,
    #[serde(default)]
    pub intent: String,
    pub sections: Vec<GuideSection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unplaced_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideSection {
    pub title: String,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub diffs: Vec<GuideFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideFile {
    pub file: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, thiserror::Error)]
pub enum GuideError {
    #[error("guide is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("guide has no sections")]
    NoSections,
    #[error("guide section {0} has an empty title")]
    EmptySectionTitle(usize),
}

/// Where a file sits in a guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuidePlacement {
    pub section: usize,
    pub position: usize,
}

/// A guide file that holds the guide under a `guide` key.
#[derive(Deserialize)]
struct SavedGuideWrapper {
    guide: ReviewGuide,
}

impl ReviewGuide {
    /// Parses a guide, also one wrapped under a `guide` key, and
    /// checks its shape. Text around a single JSON object (an agent's prose or
    /// a code fence) is ignored.
    pub fn parse(text: &str) -> Result<Self, GuideError> {
        let json = extract_json_object(text).unwrap_or(text);
        let value: serde_json::Value = serde_json::from_str(json)?;
        let mut guide = if value.get("guide").is_some() && value.get("sections").is_none() {
            serde_json::from_value::<SavedGuideWrapper>(value)?.guide
        } else {
            serde_json::from_value::<ReviewGuide>(value)?
        };
        for section in &mut guide.sections {
            section.title = strip_list_number(&section.title).to_string();
        }
        guide.validate()?;
        Ok(guide)
    }

    fn validate(&self) -> Result<(), GuideError> {
        if self.sections.is_empty() {
            return Err(GuideError::NoSections);
        }
        if let Some(idx) = self.sections.iter().position(|s| s.title.trim().is_empty()) {
            return Err(GuideError::EmptySectionTitle(idx + 1));
        }
        Ok(())
    }

    /// Section and position of every file the guide places, keyed by
    /// normalized path. A file listed twice keeps its first place.
    pub fn placements(&self) -> HashMap<PathBuf, GuidePlacement> {
        let mut map = HashMap::new();
        for (section, s) in self.sections.iter().enumerate() {
            for (position, diff) in s.diffs.iter().enumerate() {
                map.entry(normalize_path(&diff.file))
                    .or_insert(GuidePlacement { section, position });
            }
        }
        map
    }

    pub fn summary_for(&self, path: &Path) -> Option<&str> {
        let wanted = normalize_path(&path.to_string_lossy());
        self.sections
            .iter()
            .flat_map(|s| s.diffs.iter())
            .find(|d| normalize_path(&d.file) == wanted)
            .map(|d| d.summary.as_str())
            .filter(|s| !s.trim().is_empty())
    }

    /// Guide files the diff does not contain.
    pub fn missing_files<'a>(&'a self, diff_paths: &[&Path]) -> Vec<&'a str> {
        let present: std::collections::HashSet<PathBuf> = diff_paths
            .iter()
            .map(|p| normalize_path(&p.to_string_lossy()))
            .collect();
        self.sections
            .iter()
            .flat_map(|s| s.diffs.iter())
            .map(|d| d.file.as_str())
            .filter(|f| !present.contains(&normalize_path(f)))
            .collect()
    }
}

/// `title` without a leading "3. " or "3) ": tuicr numbers sections itself.
pub fn strip_list_number(title: &str) -> &str {
    let title = title.trim();
    let digits = title.len() - title.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return title;
    }
    let rest = &title[digits..];
    match rest.strip_prefix('.').or_else(|| rest.strip_prefix(')')) {
        Some(after) if after.starts_with(char::is_whitespace) => after.trim_start(),
        _ => title,
    }
}

fn normalize_path(path: &str) -> PathBuf {
    PathBuf::from(path.trim().trim_start_matches("./"))
}

fn extract_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| &text[start..=end])
}

#[cfg(test)]
mod tests {
    #[test]
    fn should_drop_list_numbers_from_section_titles() {
        let guide = ReviewGuide::parse(
            r#"{"title":"T","sections":[
                {"title":"1. Package wiring","overview":"","diffs":[]},
                {"title":"2) The transport","overview":"","diffs":[]},
                {"title":"3.0 migration","overview":"","diffs":[]},
                {"title":"2024 roadmap","overview":"","diffs":[]}]}"#,
        )
        .unwrap();
        let titles: Vec<&str> = guide.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Package wiring",
                "The transport",
                "3.0 migration",
                "2024 roadmap"
            ]
        );
    }

    use super::*;

    const GUIDE: &str = r#"{
        "title": "Add login",
        "intent": "Users can log in.",
        "sections": [
            {"title": "Model", "overview": "The **user** type.", "diffs": [
                {"file": "src/user.rs", "summary": "New user type"},
                {"file": "./src/auth.rs", "summary": ""}
            ]},
            {"title": "Tests", "overview": "", "diffs": [{"file": "tests/login.rs", "summary": "Login test"}]}
        ],
        "unplacedFiles": ["README.md"]
    }"#;

    #[test]
    fn should_parse_a_plain_guide() {
        let guide = ReviewGuide::parse(GUIDE).unwrap();
        assert_eq!(guide.title, "Add login");
        assert_eq!(guide.sections.len(), 2);
        assert_eq!(guide.unplaced_files, vec!["README.md"]);
    }

    #[test]
    fn should_parse_a_guide_wrapped_under_a_guide_key() {
        let saved =
            format!(r#"{{"version": 1, "title": "x", "guide": {GUIDE}, "reviewed": [false]}}"#);
        let guide = ReviewGuide::parse(&saved).unwrap();
        assert_eq!(guide.sections[1].title, "Tests");
    }

    #[test]
    fn should_parse_a_guide_wrapped_in_agent_prose() {
        let text = format!("Here is the guide:\n```json\n{GUIDE}\n```\nDone.");
        assert!(ReviewGuide::parse(&text).is_ok());
    }

    #[test]
    fn should_reject_a_guide_without_sections() {
        let err = ReviewGuide::parse(r#"{"title": "t", "sections": []}"#).unwrap_err();
        assert!(matches!(err, GuideError::NoSections));
    }

    #[test]
    fn should_place_files_by_normalized_path() {
        let guide = ReviewGuide::parse(GUIDE).unwrap();
        let placements = guide.placements();
        assert_eq!(
            placements[&PathBuf::from("src/auth.rs")],
            GuidePlacement {
                section: 0,
                position: 1
            }
        );
        assert_eq!(placements[&PathBuf::from("tests/login.rs")].section, 1);
    }

    #[test]
    fn should_return_only_non_empty_summaries() {
        let guide = ReviewGuide::parse(GUIDE).unwrap();
        assert_eq!(
            guide.summary_for(Path::new("src/user.rs")),
            Some("New user type")
        );
        assert_eq!(guide.summary_for(Path::new("src/auth.rs")), None);
    }

    #[test]
    fn should_list_guide_files_missing_from_the_diff() {
        let guide = ReviewGuide::parse(GUIDE).unwrap();
        let missing = guide.missing_files(&[Path::new("src/user.rs"), Path::new("src/auth.rs")]);
        assert_eq!(missing, vec!["tests/login.rs"]);
    }
}
