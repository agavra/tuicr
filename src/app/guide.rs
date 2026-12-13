use crate::model::{FileKind, ReviewGuide, classify_path};

use super::*;

/// How to write a guide: replaced by `[guide] prompt`.
pub const DEFAULT_GUIDE_INSTRUCTIONS: &str = r#"You are writing a Guided Review: a walkthrough that helps a human review a diff in a sensible reading order.

Group the changed files into 2-8 sections of related changes, ordered so each section builds on the ones before it (models before the code that uses them, the core change before tests and wiring). For each section write a short title and an overview in plain markdown (2-5 sentences): what changed, why, and what the reviewer should look at closely. Bold the one thing that most deserves attention, if any. For each file write a one-line summary of its change. Put trivial files such as lockfiles or generated code in `unplacedFiles`."#;

/// The guide JSON shape tuicr reads. Always follows the instructions.
const GUIDE_FORMAT: &str = r#"Every file must appear exactly once, either in a section's `diffs` or in `unplacedFiles`. Use each path exactly as the review lists it. Don't number the section titles: tuicr numbers them.

Reply with only this JSON object, no prose and no code fence:
{"title": "...", "intent": "one or two sentences on what the change does for its users", "sections": [{"title": "...", "overview": "...", "diffs": [{"file": "path", "summary": "..."}]}], "unplacedFiles": []}"#;

/// The prompt an agent follows to write a guide, with `custom`
/// instructions in place of the default ones.
pub fn guide_prompt(custom: Option<&str>) -> String {
    let instructions = custom.map(str::trim).filter(|s| !s.is_empty());
    format!(
        "{}\n\n{GUIDE_FORMAT}\n",
        instructions.unwrap_or(DEFAULT_GUIDE_INSTRUCTIONS)
    )
}

/// The guide section a file belongs to on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuideGroup {
    /// Commit messages lead, before any section.
    Lead,
    Section(usize),
    /// Files the guide does not place, or lists as unplaced.
    Unplaced,
}

impl App {
    /// The guide that shapes the view: present and not switched off.
    pub fn active_guide(&self) -> Option<&ReviewGuide> {
        self.session.guide.as_ref().filter(|_| self.guide_view)
    }

    pub(in crate::app) fn refresh_guide_placements(&mut self) {
        self.guide_placements = self
            .session
            .guide
            .as_ref()
            .map(ReviewGuide::placements)
            .unwrap_or_default();
    }

    pub fn guide_group(&self, file: &DiffFile) -> GuideGroup {
        if file.is_commit_message {
            return GuideGroup::Lead;
        }
        match self.guide_placements.get(file.display_path()) {
            Some(placement) => GuideGroup::Section(placement.section),
            None => GuideGroup::Unplaced,
        }
    }

    pub fn guide_group_of(&self, file_idx: usize) -> Option<GuideGroup> {
        self.diff_files.get(file_idx).map(|f| self.guide_group(f))
    }

    /// Sort key that puts `diff_files` in guide order. Files the guide does
    /// not place keep their directory order after every section.
    pub(in crate::app) fn guide_sort_key(&self, file: &DiffFile) -> (usize, FileKind, usize) {
        match self.guide_group(file) {
            GuideGroup::Lead => (0, FileKind::Code, 0),
            GuideGroup::Section(section) => (
                section + 1,
                self.file_kind(file),
                self.guide_placements
                    .get(file.display_path())
                    .map_or(0, |placement| placement.position),
            ),
            GuideGroup::Unplaced => (usize::MAX, self.file_kind(file), 0),
        }
    }

    pub fn file_kind(&self, file: &DiffFile) -> FileKind {
        if file.is_commit_message {
            FileKind::Code
        } else if self.is_generated_file(file.display_path()) {
            FileKind::Generated
        } else {
            classify_path(file.display_path())
        }
    }

    /// Files of one kind within a guide group, in display order.
    pub fn guide_kind_files(&self, group: GuideGroup, kind: FileKind) -> Vec<usize> {
        self.guide_group_files(group)
            .into_iter()
            .filter(|&idx| self.file_kind(&self.diff_files[idx]) == kind)
            .collect()
    }

    /// Re-sorts the files after the guide changed or was switched on or off.
    pub(in crate::app) fn apply_guide_order(&mut self) {
        let at_top = self.diff_state.cursor_line == 0;
        let current_path = self.current_file_path().cloned();
        self.refresh_guide_placements();
        if self.active_guide().is_none() {
            // Guide order shuffled files within their directories; restore
            // the path order the VCS lists them in.
            self.diff_files
                .sort_by(|a, b| a.display_path().cmp(b.display_path()));
        }
        self.clear_expanded_gaps();
        self.sort_files_by_directory(true);
        self.rebuild_annotations();
        let current_idx = current_path.and_then(|path| {
            self.diff_files
                .iter()
                .position(|f| f.display_path() == &path)
        });
        match current_idx {
            Some(idx) if !at_top => self.jump_to_file(idx),
            _ => self.go_to_guide_overview(),
        }
        self.ensure_valid_tree_selection();
    }

    pub fn go_to_guide_overview(&mut self) {
        self.diff_state.cursor_line = 0;
        self.diff_state.scroll_offset = 0;
        if let Some(idx) = self
            .diff_files
            .iter()
            .position(|f| self.file_passes_filter(f))
        {
            self.diff_state.current_file_idx = idx;
        }
        self.file_list_state.select(0);
    }

    /// Attaches a guide to the review (or removes it with `None`) and saves.
    pub fn set_guide(&mut self, guide: Option<ReviewGuide>) {
        let had_guide = self.session.guide.is_some();
        self.session.guide = guide;
        self.guide_view = true;
        self.dirty = true;
        self.diff_state.cursor_line = 0;
        self.apply_guide_order();
        if let Err(err) = self.save_current_session_merging_external() {
            self.set_warning(format!("Guide not saved: {err}"));
            return;
        }
        self.dirty = false;
        match self.session.guide.as_ref() {
            Some(guide) => {
                let missing = self.guide_missing_file_count();
                let mut message = format!(
                    "Guide: {} \u{00b7} {} sections",
                    guide.title,
                    guide.sections.len()
                );
                if missing > 0 {
                    message.push_str(&format!(" \u{00b7} {missing} guide files not in this diff"));
                }
                self.set_message(message);
            }
            None if had_guide => self.set_message("Guide removed"),
            None => {}
        }
    }

    /// Attaches a `--guide` once a diff has loaded. Returns true when it did.
    pub fn apply_pending_guide(&mut self) -> bool {
        if self.pending_guide.is_none()
            || self.has_pending_pr_work()
            || self.diff_files.iter().all(|f| f.is_commit_message)
        {
            return false;
        }
        let guide = self.pending_guide.take();
        self.set_guide(guide);
        true
    }

    fn guide_missing_file_count(&self) -> usize {
        let Some(guide) = self.session.guide.as_ref() else {
            return 0;
        };
        let paths: Vec<&std::path::Path> = self
            .diff_files
            .iter()
            .map(|f| f.display_path().as_path())
            .collect();
        guide.missing_files(&paths).len()
    }

    pub fn toggle_guide_view(&mut self) {
        if self.session.guide.is_none() {
            self.set_message("No guide \u{00b7} :guide-copy copies a request for your agent");
            return;
        }
        self.guide_view = !self.guide_view;
        self.apply_guide_order();
        self.set_message(if self.guide_view {
            "Guide on"
        } else {
            "Guide off"
        });
    }

    /// Files of a group that the tree shows, in order.
    pub fn guide_group_files(&self, group: GuideGroup) -> Vec<usize> {
        self.diff_files
            .iter()
            .enumerate()
            .filter(|(_, f)| self.file_passes_filter(f) && self.guide_group(f) == group)
            .map(|(idx, _)| idx)
            .collect()
    }

    /// Reviewed and total files of a group, over the files in the diff.
    pub fn guide_group_progress(&self, group: GuideGroup) -> (usize, usize) {
        let files: Vec<&DiffFile> = self
            .diff_files
            .iter()
            .filter(|f| self.file_matches_patterns(f) && self.guide_group(f) == group)
            .collect();
        let reviewed = files
            .iter()
            .filter(|f| self.session.is_file_reviewed(f.display_path()))
            .count();
        (reviewed, files.len())
    }

    /// The groups the tree shows, in order.
    pub fn guide_visible_groups(&self) -> Vec<GuideGroup> {
        let mut groups: Vec<GuideGroup> = Vec::new();
        for file in &self.diff_files {
            if !self.file_passes_filter(file) {
                continue;
            }
            let group = self.guide_group(file);
            if group != GuideGroup::Lead && groups.last() != Some(&group) {
                groups.push(group);
            }
        }
        groups
    }

    /// The group of the file under the cursor (the first group while the
    /// cursor sits on the overview above every file).
    pub fn is_guide_overview_shown(&self) -> bool {
        self.active_guide().is_some()
            && (self.diff_state.cursor_line == 0 || self.is_cursor_in_overview())
    }

    pub fn current_guide_group(&self) -> Option<GuideGroup> {
        self.active_guide()?;
        if self.diff_state.cursor_line == 0 || self.is_cursor_in_overview() {
            return None;
        }
        self.guide_group_of(self.diff_state.current_file_idx)
            .filter(|g| *g != GuideGroup::Lead)
    }

    pub fn next_guide_section(&mut self) {
        self.step_guide_section(true);
    }

    pub fn prev_guide_section(&mut self) {
        self.step_guide_section(false);
    }

    fn step_guide_section(&mut self, forward: bool) {
        if self.active_guide().is_none() {
            self.set_message("No guide \u{00b7} :guide-copy copies a request for your agent");
            return;
        }
        let groups = self.guide_visible_groups();
        if groups.is_empty() {
            return;
        }
        let current = self
            .current_guide_group()
            .and_then(|g| groups.iter().position(|x| *x == g));
        let target = match (current, forward) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(idx), true) => (idx + 1 < groups.len()).then_some(idx + 1),
            (Some(idx), false) => idx.checked_sub(1),
        };
        let Some(target) = target else {
            self.set_message(if forward {
                "Last section"
            } else {
                "First section"
            });
            return;
        };
        if let Some(&file_idx) = self.guide_group_files(groups[target]).first() {
            self.jump_to_file(file_idx);
        }
    }

    pub fn jump_to_guide_kind(&mut self, group: GuideGroup, kind: FileKind) {
        if let Some(&file_idx) = self.guide_kind_files(group, kind).first() {
            self.jump_to_file(file_idx);
        }
    }

    pub fn jump_to_guide_group(&mut self, group: GuideGroup) {
        if let Some(&file_idx) = self.guide_group_files(group).first() {
            self.jump_to_file(file_idx);
        }
    }

    /// Marks every file of the current section reviewed, or unreviewed when
    /// they all already are.
    pub fn toggle_section_reviewed(&mut self) {
        let Some(group) = self.current_guide_group() else {
            self.set_message("Not in a guide section");
            return;
        };
        self.toggle_group_reviewed(group);
    }

    pub fn toggle_group_reviewed(&mut self, group: GuideGroup) {
        let paths: Vec<PathBuf> = self
            .diff_files
            .iter()
            .filter(|f| self.file_matches_patterns(f) && self.guide_group(f) == group)
            .map(|f| f.display_path().clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        let all_reviewed = paths.iter().all(|p| self.session.is_file_reviewed(p));
        for path in &paths {
            self.collapse_override.remove(path);
            if let Some(review) = self.session.get_file_mut(path) {
                review.reviewed = !all_reviewed;
            }
        }
        self.revealed_reviewed_file = None;
        self.dirty = true;
        self.rebuild_annotations();
        self.ensure_valid_tree_selection();
        let title = self.guide_group_title(group);
        if all_reviewed {
            self.set_message(format!("Section unreviewed: {title}"));
        } else {
            self.set_message(format!("Section reviewed: {title}"));
            let groups = self.guide_visible_groups();
            let next = groups
                .iter()
                .skip_while(|g| **g != group)
                .skip(1)
                .find(|g| {
                    let (done, total) = self.guide_group_progress(**g);
                    done < total
                })
                .copied();
            match next {
                Some(next) => self.jump_to_guide_group(next),
                None => {
                    if let Some(&file_idx) = self.guide_group_files(group).first() {
                        self.jump_to_file(file_idx);
                    }
                }
            }
        }
    }

    pub fn guide_group_title(&self, group: GuideGroup) -> String {
        match (group, self.session.guide.as_ref()) {
            (GuideGroup::Section(idx), Some(guide)) => guide
                .sections
                .get(idx)
                .map(|s| crate::model::guide::strip_list_number(&s.title).to_string())
                .unwrap_or_default(),
            (GuideGroup::Lead, _) => "Commit messages".to_string(),
            _ => "Not in the guide".to_string(),
        }
    }

    /// One-based number of a section among those the tree shows.
    pub fn guide_group_number(&self, group: GuideGroup) -> Option<usize> {
        self.guide_visible_groups()
            .iter()
            .position(|g| *g == group)
            .map(|idx| idx + 1)
    }
}

impl App {
    /// What `<leader>G` copies: a request an agent can act on to write and
    /// attach a guide for this review.
    pub fn guide_request_text(&self) -> String {
        let slug = self.session_slug();
        let mut out = String::new();
        if let Some(slug) = &slug {
            out.push_str(&format!("## Session: {slug}\n\n"));
        }
        out.push_str("Write a guided review for this tuicr review and attach it.\n\n");
        let scope = match &self.diff_source {
            DiffSource::PullRequest(pr) => Some(format!(
                "Reviewing pull request {}#{}: {}\nURL: {}",
                pr.key.repository.display_name(),
                pr.key.number,
                pr.title,
                pr.url
            )),
            DiffSource::WorkingTree => Some("Reviewing the working tree changes".to_string()),
            other => crate::output::markdown::scope_banner(other),
        };
        if let Some(scope) = scope {
            out.push_str(&format!("{scope}\n\n"));
        }
        out.push_str("Files in the review:\n");
        for file in self.diff_files.iter().filter(|f| !f.is_commit_message) {
            out.push_str(&format!("- {}\n", file.display_path().display()));
        }
        out.push('\n');
        out.push_str(&guide_prompt(self.guide_prompt.as_deref()));
        let session = slug
            .map(|slug| format!("--session '{slug}'"))
            .unwrap_or_else(|| "--session <slug from `tuicr review list`>".to_string());
        out.push_str(&format!(
            "\nThen attach it: `tuicr review guide set {session} guide.json`, or pipe the JSON to `tuicr review guide set {session} -`. The open tuicr shows it within a second.\n"
        ));
        out
    }
}
