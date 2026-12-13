use super::*;
use crate::model::FileKind;

impl App {
    pub fn set_compact_folders(&mut self, enabled: bool) {
        self.compact_folders = enabled;
        self.ensure_valid_tree_selection();
    }

    pub fn file_list_down(&mut self, n: usize) {
        let visible_items = self.build_visible_items();
        let max_idx = visible_items.len().saturating_sub(1);
        let new_idx = (self.file_list_state.selected() + n).min(max_idx);
        self.file_list_state.select(new_idx);
        self.follow_file_list_in_single_file_view();
    }

    pub fn file_list_up(&mut self, n: usize) {
        let new_idx = self.file_list_state.selected().saturating_sub(n);
        self.file_list_state.select(new_idx);
        self.follow_file_list_in_single_file_view();
    }

    /// In single-file view the diff panel always shows one file at a time,
    /// so navigating the file list with j/k should reveal the highlighted
    /// file immediately instead of waiting for Enter. Skips directories
    /// (jumping there has no diff target) and no-ops outside single-file
    /// view to keep multi-file scrolling exactly as before.
    fn follow_file_list_in_single_file_view(&mut self) {
        if !self.is_single_file_view {
            return;
        }
        if let Some(FileTreeItem::File { file_idx, .. }) = self.get_selected_tree_item() {
            self.jump_to_file(file_idx);
        }
    }

    /// Scroll the file-list viewport down by `lines` without moving the
    /// selection unless it would fall off the top of the viewport.
    pub fn file_list_viewport_scroll_down(&mut self, lines: usize) {
        let total = self.build_visible_items().len();
        let viewport = self.file_list_state.viewport_height.max(1);
        let max_offset = total.saturating_sub(viewport);
        let new_offset = (self.file_list_state.list_state.offset() + lines).min(max_offset);
        *self.file_list_state.list_state.offset_mut() = new_offset;
        if self.file_list_state.selected() < new_offset {
            self.file_list_state.select(new_offset);
        }
    }

    /// Scroll the file-list viewport up by `lines` without moving the
    /// selection unless it would fall off the bottom of the viewport.
    pub fn file_list_viewport_scroll_up(&mut self, lines: usize) {
        let viewport = self.file_list_state.viewport_height.max(1);
        let new_offset = self
            .file_list_state
            .list_state
            .offset()
            .saturating_sub(lines);
        *self.file_list_state.list_state.offset_mut() = new_offset;
        let max_visible = (new_offset + viewport).saturating_sub(1);
        if self.file_list_state.selected() > max_visible {
            self.file_list_state.select(max_visible);
        }
    }

    pub fn file_list_idx_at_screen_row(&self, screen_row: u16) -> Option<usize> {
        let inner = self.file_list_inner_area?;
        if screen_row < inner.y || screen_row >= inner.y + inner.height {
            return None;
        }
        let rel = (screen_row - inner.y) as usize;
        let idx = self.file_list_state.list_state.offset() + rel;
        let total = self.build_visible_items().len();
        (idx < total).then_some(idx)
    }

    pub fn toggle_diff_view_mode(&mut self) {
        if self.is_pristine_mode {
            // Side-by-side has nothing to show in pristine mode: there is no
            // diff, so the two panes would render identical content. Keep
            // the view unified and tell the user why the toggle did nothing.
            self.set_message("side-by-side not available in pristine mode");
            return;
        }
        self.diff_view_mode = match self.diff_view_mode {
            DiffViewMode::Unified => DiffViewMode::SideBySide,
            DiffViewMode::SideBySide => DiffViewMode::Unified,
        };
        let mode_name = match self.diff_view_mode {
            DiffViewMode::Unified => "unified",
            DiffViewMode::SideBySide => "side-by-side",
        };
        self.set_message(format!("Diff view mode: {mode_name}"));
        self.rebuild_annotations();
    }

    pub fn toggle_file_list(&mut self) {
        self.show_file_list = !self.show_file_list;
        if !self.show_file_list
            && matches!(
                self.focused_panel,
                FocusedPanel::FileList | FocusedPanel::Comments
            )
        {
            self.focused_panel = FocusedPanel::Diff;
        }
        let status = if self.show_file_list {
            "visible"
        } else {
            "hidden"
        };
        self.set_message(format!("File list: {status}"));
    }

    /// Toggle single-file view. When on, the diff panel renders only the
    /// currently focused file instead of the full continuous-scroll
    /// concatenation. Annotations, navigation, and export work the same
    /// way on the rendered subset.
    pub fn toggle_single_file_view(&mut self) {
        self.is_single_file_view = !self.is_single_file_view;
        self.revealed_reviewed_file = None;
        if !self.is_single_file_view {
            self.revealed_reviewed_hunk = None;
        }
        // `calculate_file_scroll_offset` changes meaning across modes
        // (single-file stops at review-comments header, all-files
        // accumulates), so re-snap the viewport to the current file.
        let start = self.calculate_file_scroll_offset(self.diff_state.current_file_idx);
        self.diff_state.scroll_offset = start;
        self.diff_state.cursor_line = start;
        let status = if self.is_single_file_view {
            "single file"
        } else {
            "all files"
        };
        self.set_message(format!("View: {status}"));
        self.rebuild_annotations();
    }

    pub(in crate::app) fn sort_files_by_directory(&mut self, reset_position: bool) {
        use std::collections::BTreeMap;

        self.file_line_count_cache.clear();

        let current_path = if !reset_position {
            self.current_file_path().cloned()
        } else {
            None
        };

        let mut dir_map: BTreeMap<Vec<String>, Vec<DiffFile>> = BTreeMap::new();
        let mut commit_msg_files: Vec<DiffFile> = Vec::new();

        for file in self.diff_files.drain(..) {
            if file.is_commit_message {
                commit_msg_files.push(file);
                continue;
            }
            // Key on the parent's components, not on the joined parent
            // string. `build_visible_items` emits a directory header only the
            // first time it sees a directory, so every subtree has to come out
            // of here contiguous. A flat string sort breaks that whenever a
            // sibling shares a prefix, because '.' and '-' sort before '/':
            // "ChronoStream.BuildTests" lands between "ChronoStream" and
            // "ChronoStream/Subdir", and the orphaned half then renders
            // indented under the sibling.
            let dir: Vec<String> = file
                .display_path()
                .parent()
                .map(|parent| {
                    parent
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().to_string())
                        .collect()
                })
                .unwrap_or_default();

            dir_map.entry(dir).or_default().push(file);
        }

        self.diff_files.extend(commit_msg_files);
        for (_dir, files) in dir_map {
            self.diff_files.extend(files);
        }

        self.refresh_guide_placements();
        if self.active_guide().is_some() {
            let mut files = std::mem::take(&mut self.diff_files);
            files.sort_by_cached_key(|file| self.guide_sort_key(file));
            self.diff_files = files;
        }

        if let Some(path) = current_path
            && let Some(idx) = self
                .diff_files
                .iter()
                .position(|f| f.display_path() == &path)
        {
            self.jump_to_file(idx);
            return;
        }

        // Minimal mode lands on the first file after a reload too, not only at
        // startup, so a commit switch or refresh never opens on the empty overview.
        if self.minimal_ui && self.diff_files.iter().any(|f| self.file_passes_filter(f)) {
            self.apply_minimal_ui_start();
            if !self.pending_minimal_ui_start {
                return;
            }
        }

        // Start at the overview position (review comments header)
        // so the diff title shows total stats on launch. A deferred minimal
        // landing moves on from here after the first render.
        self.diff_state.cursor_line = 0;
        self.diff_state.scroll_offset = 0;
        self.diff_state.current_file_idx = 0;
    }

    pub fn expand_all_dirs(&mut self) {
        use std::path::Path;

        self.expanded_dirs.clear();
        for file in &self.diff_files {
            let path = file.display_path();
            let mut current = path.parent();
            while let Some(parent) = current {
                if parent != Path::new("") {
                    self.expanded_dirs
                        .insert(parent.to_string_lossy().to_string());
                }
                current = parent.parent();
            }
        }
        self.ensure_valid_tree_selection();
    }

    /// Collapsed folders that a PR reload should leave collapsed: those whose
    /// part of the whole-PR diff is the same in `new_files`. Call it before
    /// the reload replaces `diff_files`.
    pub(in crate::app) fn unchanged_collapsed_dirs(&self, new_files: &[DiffFile]) -> Vec<String> {
        use std::path::Path;

        // A narrowed commit selection shows only part of the PR.
        let old_files = self.range_diff_files.as_ref().unwrap_or(&self.diff_files);
        let subtree = |files: &[DiffFile], dir: &str| {
            files
                .iter()
                .filter(|f| !f.is_commit_message && f.display_path().starts_with(dir))
                .map(|f| {
                    let state = (f.old_path.clone(), f.status, f.content_hash);
                    (f.display_path().clone(), state)
                })
                .collect::<HashMap<_, _>>()
        };
        let collapsed: HashSet<String> = self
            .diff_files
            .iter()
            .flat_map(|f| f.display_path().ancestors().skip(1))
            .filter(|dir| *dir != Path::new(""))
            .map(|dir| dir.to_string_lossy().into_owned())
            .filter(|dir| !self.expanded_dirs.contains(dir))
            .collect();
        collapsed
            .into_iter()
            .filter(|dir| subtree(old_files, dir) == subtree(new_files, dir))
            .collect()
    }

    pub(in crate::app) fn collapse_dirs(&mut self, dirs: &[String]) {
        for dir in dirs {
            self.expanded_dirs.remove(dir);
        }
        self.ensure_valid_tree_selection();
    }

    pub fn collapse_all_dirs(&mut self) {
        self.expanded_dirs.clear();
        self.ensure_valid_tree_selection();
    }

    pub fn toggle_directory(&mut self, dir_path: &str) {
        let expanded = self
            .build_visible_items()
            .iter()
            .find_map(|item| match item {
                FileTreeItem::Directory { path, expanded, .. } if path == dir_path => {
                    Some(*expanded)
                }
                _ => None,
            })
            .unwrap_or_else(|| self.expanded_dirs.contains(dir_path));
        if expanded {
            self.expanded_dirs.remove(dir_path);
            if let Some(tree_idx) = self
                .build_visible_items()
                .iter()
                .position(|item| match item {
                    FileTreeItem::Directory { path, .. } => path == dir_path,
                    FileTreeItem::File { .. }
                    | FileTreeItem::Section { .. }
                    | FileTreeItem::GuideOverview
                    | FileTreeItem::KindHeading { .. } => false,
                })
            {
                self.file_list_state.select(tree_idx);
            } else {
                self.ensure_valid_tree_selection();
            }
        } else {
            if self.compact_folders {
                // A compact row can contain closed intermediate directories,
                // notably after collapse-all. Open the whole represented chain.
                for ancestor in std::path::Path::new(dir_path).ancestors() {
                    if !ancestor.as_os_str().is_empty() {
                        self.expanded_dirs
                            .insert(ancestor.to_string_lossy().into_owned());
                    }
                }
            } else {
                self.expanded_dirs.insert(dir_path.to_string());
            }
        }
    }

    pub(in crate::app) fn ensure_valid_tree_selection(&mut self) {
        use std::path::Path;

        let visible_items = self.build_visible_items();
        if visible_items.is_empty() {
            self.file_list_state.select(0);
            return;
        }

        let current_file_idx = self.diff_state.current_file_idx;
        let file_tree_idx = visible_items.iter().position(|item| {
            matches!(item, FileTreeItem::File { file_idx, .. } if *file_idx == current_file_idx)
        });

        if let Some(tree_idx) = file_tree_idx {
            self.file_list_state.select(tree_idx);
        } else {
            if let Some(file) = self.diff_files.get(current_file_idx) {
                let file_path = file.display_path();
                let mut current = file_path.parent();
                while let Some(parent) = current {
                    if parent != Path::new("") {
                        let parent_str = parent.to_string_lossy().to_string();
                        for (tree_idx, item) in visible_items.iter().enumerate() {
                            if let FileTreeItem::Directory { path, .. } = item
                                && *path == parent_str
                            {
                                self.file_list_state.select(tree_idx);
                                return;
                            }
                        }
                    }
                    current = parent.parent();
                }
            }
            self.file_list_state.select(0);
        }
    }

    pub fn build_visible_items(&self) -> Vec<FileTreeItem> {
        use std::path::Path;

        let single_children = if self.compact_folders {
            self.single_child_directories()
        } else {
            HashMap::new()
        };
        if self.active_guide().is_some() {
            return self.build_guide_items();
        }
        let mut items = Vec::new();
        let mut seen_dirs: HashSet<String> = HashSet::new();

        for (file_idx, file) in self.diff_files.iter().enumerate() {
            // Filtered-out files contribute no row and no ancestor
            // directories, so a directory whose children are all hidden
            // disappears with them.
            if !self.file_passes_filter(file) {
                continue;
            }
            let path = file.display_path();

            let mut ancestors: Vec<String> = Vec::new();
            let mut current = path.parent();
            while let Some(parent) = current {
                if parent != Path::new("") {
                    ancestors.push(parent.to_string_lossy().to_string());
                }
                current = parent.parent();
            }
            ancestors.reverse();

            let mut visible = true;
            let mut start = 0;
            let mut depth = 0;
            while start < ancestors.len() && visible {
                let mut end = start;
                while end + 1 < ancestors.len()
                    && single_children
                        .get(&ancestors[end])
                        .and_then(Option::as_ref)
                        == Some(&ancestors[end + 1])
                {
                    end += 1;
                }
                let dir = &ancestors[end];
                let expanded = ancestors[start..=end]
                    .iter()
                    .all(|path| self.expanded_dirs.contains(path));
                if seen_dirs.insert(dir.clone()) {
                    let parent = Path::new(&ancestors[start])
                        .parent()
                        .unwrap_or(Path::new(""));
                    let label = Path::new(dir)
                        .strip_prefix(parent)
                        .unwrap_or(Path::new(dir))
                        .to_string_lossy()
                        .into_owned();
                    items.push(FileTreeItem::Directory {
                        path: dir.clone(),
                        label,
                        depth,
                        expanded,
                    });
                }
                visible = expanded;
                depth += 1;
                start = end + 1;
            }

            if visible {
                items.push(FileTreeItem::File { file_idx, depth });
            }
        }

        items
    }

    /// Guide view: a heading per section, then its files flat, in guide order.
    fn build_guide_items(&self) -> Vec<FileTreeItem> {
        let mut items = vec![FileTreeItem::GuideOverview];
        let mut last_group = None;
        let mut last_kind = FileKind::Code;
        for (file_idx, file) in self.diff_files.iter().enumerate() {
            if !self.file_passes_filter(file) {
                continue;
            }
            let group = self.guide_group(file);
            if group == super::guide::GuideGroup::Lead {
                items.push(FileTreeItem::File { file_idx, depth: 0 });
                continue;
            }
            let kind = self.file_kind(file);
            if last_group != Some(group) {
                items.push(FileTreeItem::Section { group });
                last_group = Some(group);
                last_kind = FileKind::Code;
            }
            if kind != last_kind {
                items.push(FileTreeItem::KindHeading { group, kind });
                last_kind = kind;
            }
            items.push(FileTreeItem::File { file_idx, depth: 1 });
        }
        items
    }

    /// `Some(child)` identifies a mergeable directory; `None` marks a
    /// branch point or a directory containing a direct file. Expansion state
    /// does not affect chain shape, so collapsed rows keep their full label.
    fn single_child_directories(&self) -> HashMap<String, Option<String>> {
        let mut children: HashMap<String, Option<String>> = HashMap::new();
        for file in self
            .diff_files
            .iter()
            .filter(|file| self.file_passes_filter(file))
        {
            let Some(directory) = file.display_path().parent() else {
                continue;
            };
            children.insert(directory.to_string_lossy().into_owned(), None);
            let mut child = directory;
            while let Some(parent) = child.parent() {
                if parent.as_os_str().is_empty() {
                    break;
                }
                let child_path = child.to_string_lossy().into_owned();
                children
                    .entry(parent.to_string_lossy().into_owned())
                    .and_modify(|existing| {
                        if existing.as_ref() != Some(&child_path) {
                            *existing = None;
                        }
                    })
                    .or_insert(Some(child_path));
                child = parent;
            }
        }
        children
    }

    pub fn get_selected_tree_item(&self) -> Option<FileTreeItem> {
        let visible_items = self.build_visible_items();
        let selected_idx = self.file_list_state.selected();
        visible_items.get(selected_idx).cloned()
    }
}
