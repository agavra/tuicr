use super::*;
use crate::ui::row_height::annotation_row_height;

/// Logical rows from the annotation walk. Both coordinates in
/// `file_start_offsets` increase, so either can be searched independently.
#[derive(Default)]
pub(super) struct NavigationIndex {
    pub(super) valid: bool,
    pub(super) overview_rows: usize,
    pub(super) total_diff_lines: usize,
    pub(super) file_start_offsets: Vec<(usize, usize)>,
    pub(super) hunk_rows: Vec<usize>,
}

impl App {
    pub fn cursor_down(&mut self, lines: usize) {
        let max_line = self.max_cursor_line();
        let prev_cursor = self.diff_state.cursor_line;
        let target = self.diff_state.cursor_line + lines;
        // Single-file view: first overflow press arms `primed_walk_next`
        // and parks the cursor on max. The walk consumes only when the
        // Down key was released between the two presses
        // (`down_released_since_arm`) -- a held-j sequence emits Press,
        // Repeat, Repeat, ..., Release and never satisfies the gate.
        // Terminals without kitty keyboard reporting never emit Release
        // and send every auto-repeat as a Press, so a held j can't be told
        // from a second press. There the walk is off and the cursor
        // clamps to the file's last line below; `}` still switches files.
        self.primed_walk_prev = false;
        if self.is_single_file_view && self.supports_keyboard_enhancement && target > max_line {
            if self.primed_walk_next && self.down_released_since_arm {
                let next_idx = ((self.diff_state.current_file_idx + 1)..self.diff_files.len())
                    .find(|&idx| self.file_idx_passes_filter(idx));
                if let Some(next_idx) = next_idx {
                    let overflow = target - max_line;
                    self.primed_walk_next = false;
                    self.down_released_since_arm = false;
                    self.jump_to_file(next_idx);
                    let new_top = self.diff_state.cursor_line;
                    let new_max = self.max_cursor_line();
                    self.diff_state.cursor_line =
                        (new_top + overflow.saturating_sub(1)).min(new_max);
                    self.ensure_cursor_visible();
                    return;
                }
                self.primed_walk_next = false;
                self.down_released_since_arm = false;
            } else {
                self.primed_walk_next = true;
                self.down_released_since_arm = false;
                self.diff_state.cursor_line = max_line;
                self.ensure_cursor_visible();
                return;
            }
        } else if target != prev_cursor {
            self.primed_walk_next = false;
            self.down_released_since_arm = false;
        }
        self.diff_state.cursor_line = target.min(max_line);
        if self.diff_state.cursor_line != prev_cursor {
            // Nothing caps how far the scroll moves. When lines wrap, one
            // logical line covers several rows, so a single `j` can need a
            // multi-row jump to bring the cursor back into view.
            self.ensure_cursor_visible();
        }
        self.update_current_file_from_cursor();
    }

    pub fn cursor_up(&mut self, lines: usize) {
        // Symmetric to cursor_down: first underflow arms `primed_walk_prev`,
        // second underflow consumes only after a Up/k release event has set
        // `up_released_since_arm`. Without kitty keyboard reporting the walk
        // is off and the cursor clamps at the top of the frame below. See
        // cursor_down for the gate rationale.
        self.primed_walk_next = false;
        if self.is_single_file_view && self.supports_keyboard_enhancement {
            let file_top = self.calculate_file_scroll_offset(self.diff_state.current_file_idx);
            let prev_idx = (0..self.diff_state.current_file_idx)
                .rev()
                .find(|&idx| self.file_idx_passes_filter(idx));
            if self.diff_state.cursor_line < file_top + lines
                && let Some(prev_idx) = prev_idx
            {
                if self.primed_walk_prev && self.up_released_since_arm {
                    let underflow = (file_top + lines) - self.diff_state.cursor_line;
                    self.primed_walk_prev = false;
                    self.up_released_since_arm = false;
                    self.jump_to_file(prev_idx);
                    let new_max = self.max_cursor_line();
                    self.diff_state.cursor_line =
                        new_max.saturating_sub(underflow.saturating_sub(1));
                    self.ensure_cursor_visible();
                    return;
                }
                self.primed_walk_prev = true;
                self.up_released_since_arm = false;
                self.diff_state.cursor_line = file_top;
                self.ensure_cursor_visible();
                return;
            }
            self.primed_walk_prev = false;
            self.up_released_since_arm = false;
        }
        self.diff_state.cursor_line = self.diff_state.cursor_line.saturating_sub(lines);
        let visible_lines = self.diff_state.effective_visible_lines();
        let scroll_margin = self.diff_state.effective_scroll_margin(self.scroll_offset);
        // Enforce top margin
        if self.diff_state.cursor_line < self.diff_state.scroll_offset + scroll_margin {
            self.diff_state.scroll_offset =
                self.diff_state.cursor_line.saturating_sub(scroll_margin);
        }
        // Ensure cursor is at least within the viewport (no bottom margin enforcement,
        // just basic visibility — handles viewport shrink or wrap-mode changes).
        if self.diff_state.cursor_line >= self.diff_state.scroll_offset + visible_lines {
            self.diff_state.scroll_offset = self.diff_state.cursor_line - visible_lines + 1;
        }
        self.update_current_file_from_cursor();
    }

    pub fn scroll_down(&mut self, lines: usize) {
        // For half-page/page scrolling, move both cursor and scroll
        let max_line = self.max_cursor_line();
        let max_scroll = self.max_scroll_offset();
        self.diff_state.cursor_line = (self.diff_state.cursor_line + lines).min(max_line);
        self.diff_state.cursor_line = skip_decoration_forward(
            &self.line_annotations,
            self.diff_state.cursor_line,
            max_line,
        );
        self.diff_state.scroll_offset = (self.diff_state.scroll_offset + lines).min(max_scroll);
        self.ensure_cursor_visible();
        self.update_current_file_from_cursor();
    }

    pub fn scroll_up(&mut self, lines: usize) {
        // For half-page/page scrolling, move both cursor and scroll
        self.diff_state.cursor_line = self.diff_state.cursor_line.saturating_sub(lines);
        self.diff_state.cursor_line =
            skip_decoration_backward(&self.line_annotations, self.diff_state.cursor_line);
        self.diff_state.scroll_offset = self.diff_state.scroll_offset.saturating_sub(lines);
        self.ensure_cursor_visible();
        self.update_current_file_from_cursor();
    }

    pub fn page_down(&mut self, row_budget: usize) {
        let cursor_lines = self.page_lines_down(row_budget);
        let viewport_lines = self.page_view_lines_down(row_budget);
        let max_line = self.max_cursor_line();
        let cursor = skip_decoration_forward(
            &self.line_annotations,
            (self.diff_state.cursor_line + cursor_lines).min(max_line),
            max_line,
        );
        let scroll = (self.diff_state.scroll_offset + viewport_lines).min(self.max_scroll_offset());
        self.apply_page_position(cursor, scroll, true);
    }

    pub fn page_up(&mut self, row_budget: usize) {
        let cursor_lines = self.page_lines_up(row_budget);
        let viewport_lines = self.page_view_lines_up(row_budget);
        let cursor = skip_decoration_backward(
            &self.line_annotations,
            self.diff_state.cursor_line.saturating_sub(cursor_lines),
        );
        let scroll = self.diff_state.scroll_offset.saturating_sub(viewport_lines);
        self.apply_page_position(cursor, scroll, false);
    }

    fn apply_page_position(&mut self, cursor: usize, scroll: usize, moving_down: bool) {
        // A trailing Spacing annotation is not a valid cursor row. Do not let
        // a page motion leave it alone at the top with the cursor off-screen.
        let scroll = scroll.min(self.max_cursor_line());
        self.diff_state.scroll_offset = scroll;

        // Cursor and viewport consume their row budgets from different
        // anchors. If a tall row causes their greedy walks to land on
        // opposite sides of a wrap boundary, keep the independently
        // calculated viewport position and clamp the cursor into it.
        let first = scroll;
        let last = self.last_fully_visible_annotation(first);
        let mut cursor = cursor.clamp(first, last);
        if self.line_annotations.get(cursor).is_some_and(is_decoration) {
            cursor = if moving_down {
                let forward = skip_decoration_forward(&self.line_annotations, cursor, last);
                if self
                    .line_annotations
                    .get(forward)
                    .is_some_and(|annotation| !is_decoration(annotation))
                {
                    forward
                } else {
                    skip_decoration_backward(&self.line_annotations, last).max(first)
                }
            } else {
                let backward = skip_decoration_backward(&self.line_annotations, cursor).max(first);
                if self
                    .line_annotations
                    .get(backward)
                    .is_some_and(|annotation| !is_decoration(annotation))
                {
                    backward
                } else {
                    skip_decoration_forward(&self.line_annotations, first, last)
                }
            };
        }

        self.diff_state.cursor_line = cursor;
        self.update_current_file_from_cursor();
    }

    fn last_fully_visible_annotation(&self, start: usize) -> usize {
        let viewport = self.diff_state.viewport_height.max(1);
        let mut used = 0;
        let mut last = start;
        for idx in start..self.line_annotations.len() {
            let height = annotation_row_height(self, idx);
            if used + height > viewport {
                break;
            }
            used += height;
            last = idx;
        }
        last
    }

    pub fn scroll_view_down(&mut self, lines: usize) {
        let max_scroll = self.max_scroll_offset();
        self.diff_state.scroll_offset = (self.diff_state.scroll_offset + lines).min(max_scroll);
        let scroll_margin = self.diff_state.effective_scroll_margin(self.scroll_offset);
        let min_cursor =
            (self.diff_state.scroll_offset + scroll_margin).min(self.max_cursor_line());
        if self.diff_state.cursor_line < min_cursor {
            self.diff_state.cursor_line = min_cursor;
            self.update_current_file_from_cursor();
        }
    }

    pub fn scroll_view_up(&mut self, lines: usize) {
        self.diff_state.scroll_offset = self.diff_state.scroll_offset.saturating_sub(lines);
        let visible_lines = if self.diff_state.visible_line_count > 0 {
            self.diff_state.visible_line_count
        } else {
            self.diff_state.viewport_height.max(1)
        };
        let bottom = self.diff_state.scroll_offset + visible_lines.saturating_sub(1);
        if self.diff_state.cursor_line > bottom {
            self.diff_state.cursor_line = bottom;
            self.update_current_file_from_cursor();
        }
    }

    pub fn scroll_left(&mut self, cols: usize) {
        if self.diff_state.wrap_lines {
            return;
        }
        self.diff_state.scroll_x = self.diff_state.scroll_x.saturating_sub(cols);
    }

    /// Whether the diff is focused and split into two commentable panes, so
    /// the `<leader>` panel walk has a step to take inside it.
    fn diff_panes_are_walkable(&self) -> bool {
        self.focused_panel == FocusedPanel::Diff && self.diff_view_mode == DiffViewMode::SideBySide
    }

    /// `<leader>h` — move focus one panel left. In side-by-side view the two
    /// diff columns are stops on that walk, so with the file list on the left
    /// the order is file list → old → new, with it on the right
    /// old → new → file list, and with it on top `h`/`l` step between the
    /// diff columns or between the file list and comment navigator.
    pub fn focus_pane_left(&mut self) {
        match self.file_list_position {
            FileListPosition::Left => self.focus_toward_file_list(),
            FileListPosition::Right => self.focus_away_from_file_list(),
            FileListPosition::Top => {
                if self.focused_panel == FocusedPanel::Comments {
                    self.focused_panel = FocusedPanel::FileList;
                } else if self.diff_panes_are_walkable() {
                    self.set_cursor_side(LineSide::Old);
                }
            }
        }
    }

    /// `<leader>l` — move focus one panel right; the mirror of
    /// [`focus_pane_left`].
    pub fn focus_pane_right(&mut self) {
        match self.file_list_position {
            FileListPosition::Left => self.focus_away_from_file_list(),
            FileListPosition::Right => self.focus_toward_file_list(),
            FileListPosition::Top => {
                if self.focused_panel == FocusedPanel::FileList
                    && self.can_focus_comment_navigator()
                {
                    self.focused_panel = FocusedPanel::Comments;
                } else if self.diff_panes_are_walkable() {
                    self.set_cursor_side(LineSide::New);
                }
            }
        }
    }

    /// The side-by-side column that borders the file list.
    fn diff_side_nearest_file_list(&self) -> LineSide {
        match self.file_list_position {
            FileListPosition::Left | FileListPosition::Top => LineSide::Old,
            FileListPosition::Right => LineSide::New,
        }
    }

    /// One step of the panel walk toward the file list: from the far diff
    /// column to the near one, then out to the file list (if shown).
    fn focus_toward_file_list(&mut self) {
        let near = self.diff_side_nearest_file_list();
        if self.diff_panes_are_walkable() && self.cursor_side != near {
            self.set_cursor_side(near);
            return;
        }
        if self.show_file_list {
            self.focused_panel = FocusedPanel::FileList;
        }
    }

    /// One step of the panel walk away from the file list. Entering the diff
    /// from the file list keeps whichever side was already active rather than
    /// resetting it; inside the diff it steps to the far column and stops.
    fn focus_away_from_file_list(&mut self) {
        if self.diff_panes_are_walkable() {
            let near = self.diff_side_nearest_file_list();
            if self.cursor_side == near {
                self.set_cursor_side(match near {
                    LineSide::Old => LineSide::New,
                    LineSide::New => LineSide::Old,
                });
            }
            return;
        }
        self.focused_panel = FocusedPanel::Diff;
    }

    /// `<leader>k` — move focus up: in left/right layouts comments → file list
    /// otherwise commit selector; in top layout diff → file list → commit selector.
    pub fn focus_pane_up(&mut self) {
        match self.file_list_position {
            FileListPosition::Left | FileListPosition::Right => {
                if self.focused_panel == FocusedPanel::Comments {
                    self.focused_panel = FocusedPanel::FileList;
                } else if self.has_inline_commit_selector() {
                    self.focused_panel = FocusedPanel::CommitSelector;
                }
            }
            FileListPosition::Top => {
                if self.focused_panel == FocusedPanel::Diff && self.show_file_list {
                    self.focused_panel = FocusedPanel::FileList;
                } else if self.has_inline_commit_selector() {
                    self.focused_panel = FocusedPanel::CommitSelector;
                }
            }
        }
    }

    /// `<leader>j` — move focus down: in left/right layouts file list → comments
    /// when the navigator has rows otherwise diff; in top layout commit selector
    /// → file list → diff.
    pub fn focus_pane_down(&mut self) {
        match self.file_list_position {
            FileListPosition::Left | FileListPosition::Right => {
                if self.focused_panel == FocusedPanel::FileList
                    && self.has_comment_navigator_items()
                {
                    self.focused_panel = FocusedPanel::Comments;
                } else {
                    self.focused_panel = FocusedPanel::Diff;
                }
            }
            FileListPosition::Top => {
                if self.focused_panel == FocusedPanel::CommitSelector && self.show_file_list {
                    self.focused_panel = FocusedPanel::FileList;
                } else {
                    self.focused_panel = FocusedPanel::Diff;
                }
            }
        }
    }

    /// Set the side the cursor targets in side-by-side view (drives the caret
    /// and which side a new comment attaches to).
    pub fn set_cursor_side(&mut self, side: LineSide) {
        self.cursor_side = side;
    }

    pub fn scroll_right(&mut self, cols: usize) {
        if self.diff_state.wrap_lines {
            return;
        }
        let viewport_width = if self.diff_view_mode == DiffViewMode::SideBySide {
            self.diff_state
                .viewport_width
                .saturating_sub(crate::app::sbs_overhead(self.lineno_width()) as usize)
                / 2
        } else {
            self.diff_state.viewport_width
        };
        let max_scroll_x = self
            .diff_state
            .max_content_width
            .saturating_sub(viewport_width);
        self.diff_state.scroll_x =
            (self.diff_state.scroll_x.saturating_add(cols)).min(max_scroll_x);
    }

    pub fn toggle_diff_wrap(&mut self) {
        let enabled = !self.diff_state.wrap_lines;
        self.set_diff_wrap(enabled);
    }

    pub fn set_diff_wrap(&mut self, enabled: bool) {
        // Wrap changes the render-time screen row heights. The logical
        // annotation indexes stay valid.
        self.diff_state.wrap_lines = enabled;
        if enabled {
            self.diff_state.scroll_x = 0;
        }
        let status = if self.diff_state.wrap_lines {
            "on"
        } else {
            "off"
        };
        self.set_message(format!("Diff wrapping: {status}"));
    }

    /// Adjusts scroll_offset so the cursor stays within the visible viewport,
    /// respecting the configured scroll margin (minimum lines from edge).
    pub(in crate::app) fn ensure_cursor_visible(&mut self) {
        // Use visible_line_count which is computed during render based on actual line widths.
        // Falls back to viewport_height if not yet set (before first render).
        let visible_lines = self.diff_state.effective_visible_lines();
        let max_scroll = self.max_scroll_offset();
        let scroll_margin = self.diff_state.effective_scroll_margin(self.scroll_offset);
        // Cursor too close to the top edge — scroll up
        if self.diff_state.cursor_line < self.diff_state.scroll_offset + scroll_margin {
            self.diff_state.scroll_offset =
                self.diff_state.cursor_line.saturating_sub(scroll_margin);
        }
        // Cursor too close to the bottom edge — scroll down.
        // Reduce the margin near EOF so we don't scroll to show empty space
        // when the last line is already visible (matches Vim behavior).
        let lines_below = self
            .max_cursor_line()
            .saturating_sub(self.diff_state.cursor_line);
        let bottom_margin = scroll_margin.min(lines_below);
        if self.diff_state.cursor_line + bottom_margin
            >= self.diff_state.scroll_offset + visible_lines
        {
            self.diff_state.scroll_offset =
                (self.diff_state.cursor_line + bottom_margin - visible_lines + 1).min(max_scroll);
        }
    }

    /// Position the viewport after a deliberate `]`/`[` hunk jump, according
    /// to `hunk_jump_align`. `Top` and `Center` reuse the existing `zt`/`zz`
    /// helpers, so both honour the `scroll_offset` margin and the end-of-diff
    /// clamping.
    fn align_after_jump(&mut self) {
        match self.hunk_jump_align {
            HunkJumpAlign::Visible => self.ensure_cursor_visible(),
            HunkJumpAlign::Top => self.cursor_to_top(),
            HunkJumpAlign::Center => self.center_cursor(),
        }
    }

    /// `jump_to_file` already puts the new file's header at the top, so
    /// `visible` keeps that placement instead of letting `scroll_offset` push
    /// the header down. `top`/`center` re-align from there.
    fn align_after_file_jump(&mut self) {
        if self.hunk_jump_align != HunkJumpAlign::Visible {
            self.align_after_jump();
        }
    }

    pub(in crate::app) fn scroll_offset_for_rows_above(
        &self,
        anchor: usize,
        row_budget: usize,
    ) -> usize {
        let mut result = anchor;
        let mut acc: usize = 0;
        let mut k = anchor;
        while k > 0 {
            k -= 1;
            let h = annotation_row_height(self, k);
            if acc + h > row_budget {
                break;
            }
            acc += h;
            result = k;
        }
        result
    }

    pub(crate) fn page_lines_down(&self, row_budget: usize) -> usize {
        let anchor = self.diff_state.cursor_line;
        let total = self.line_annotations.len();
        let mut acc: usize = 0;
        let mut count: usize = 0;
        let mut k = anchor + 1;
        while k < total {
            let h = annotation_row_height(self, k);
            if acc + h > row_budget {
                break;
            }
            acc += h;
            count += 1;
            k += 1;
        }
        count.max(1)
    }

    pub(crate) fn page_lines_up(&self, row_budget: usize) -> usize {
        let anchor = self.diff_state.cursor_line;
        (anchor - self.scroll_offset_for_rows_above(anchor, row_budget)).max(1)
    }

    pub(crate) fn page_view_lines_down(&self, row_budget: usize) -> usize {
        let total = self.line_annotations.len();
        let mut used = 0;
        let mut count = 0;
        let mut idx = self.diff_state.scroll_offset;
        while idx < total {
            let height = annotation_row_height(self, idx);
            if used + height > row_budget {
                break;
            }
            used += height;
            count += 1;
            idx += 1;
        }
        count.max(1)
    }

    pub(crate) fn page_view_lines_up(&self, row_budget: usize) -> usize {
        let anchor = self.diff_state.scroll_offset;
        (anchor - self.scroll_offset_for_rows_above(anchor, row_budget)).max(1)
    }

    pub fn center_cursor(&mut self) {
        let viewport = self.diff_state.viewport_height.max(1);
        let max_scroll = self.max_scroll_offset();
        self.diff_state.scroll_offset = self
            .scroll_offset_for_rows_above(self.diff_state.cursor_line, viewport / 2)
            .min(max_scroll);
    }

    pub fn cursor_to_top(&mut self) {
        let scroll_margin = self.diff_state.effective_scroll_margin(self.scroll_offset);
        let max_scroll = self.max_scroll_offset();
        self.diff_state.scroll_offset = self
            .scroll_offset_for_rows_above(self.diff_state.cursor_line, scroll_margin)
            .min(max_scroll);
    }

    pub fn cursor_to_bottom(&mut self) {
        let viewport = self.diff_state.viewport_height.max(1);
        let scroll_margin = self.diff_state.effective_scroll_margin(self.scroll_offset);
        let cursor = self.diff_state.cursor_line;
        let budget = viewport.saturating_sub(scroll_margin + annotation_row_height(self, cursor));
        let max_scroll = self.max_scroll_offset();
        self.diff_state.scroll_offset = self
            .scroll_offset_for_rows_above(cursor, budget)
            .min(max_scroll);
    }

    pub fn go_to_viewport_top(&mut self) {
        let margin = self.diff_state.effective_scroll_margin(self.scroll_offset);
        self.go_to_viewport_row(|_| margin, true);
    }

    pub fn go_to_viewport_middle(&mut self) {
        self.go_to_viewport_row(|viewport| viewport / 2, true);
    }

    pub fn go_to_viewport_bottom(&mut self) {
        let margin = self.diff_state.effective_scroll_margin(self.scroll_offset);
        self.go_to_viewport_row(
            |viewport| viewport.saturating_sub(1).saturating_sub(margin),
            false,
        );
    }

    /// Move the cursor to a visual row of the current viewport without
    /// scrolling it. Rows past the last cursor line clamp there. Decoration
    /// rows are skipped, preferring the viewport edge's direction.
    fn go_to_viewport_row(
        &mut self,
        target_row: impl FnOnce(usize) -> usize,
        prefer_forward: bool,
    ) {
        if self.line_annotations.is_empty() {
            return;
        }
        let viewport = self.diff_state.viewport_height.max(1);
        let target_row = target_row(viewport).min(viewport - 1);
        let max_cursor = self.max_cursor_line().min(self.line_annotations.len() - 1);
        let start = self.diff_state.scroll_offset.min(max_cursor);

        let mut last_visible = start;
        let mut visible_rows = 0;
        for idx in start..=max_cursor {
            if visible_rows >= viewport {
                break;
            }
            last_visible = idx;
            visible_rows += annotation_row_height(self, idx).max(1);
        }

        let mut candidate = start;
        let mut rows = 0;
        for idx in start..=last_visible {
            candidate = idx;
            let height = annotation_row_height(self, idx).max(1);
            if rows + height > target_row {
                break;
            }
            rows += height;
        }

        let Some(target) =
            self.skip_viewport_decorations(start, last_visible, candidate, prefer_forward)
        else {
            return;
        };

        self.primed_walk_next = false;
        self.primed_walk_prev = false;
        self.down_released_since_arm = false;
        self.up_released_since_arm = false;
        self.diff_state.cursor_line = target;
        self.update_current_file_from_cursor();
    }

    fn skip_viewport_decorations(
        &self,
        start: usize,
        last_visible: usize,
        candidate: usize,
        prefer_forward: bool,
    ) -> Option<usize> {
        let is_decoration_at =
            |idx: usize| self.line_annotations.get(idx).is_some_and(is_decoration);
        if !is_decoration_at(candidate) {
            return Some(candidate);
        }
        let next = (candidate + 1..=last_visible).find(|&idx| !is_decoration_at(idx));
        let prev = (start..candidate).rev().find(|&idx| !is_decoration_at(idx));
        if prefer_forward {
            next.or(prev)
        } else {
            prev.or(next)
        }
    }

    /// Apply the `--line` start position once the diff is on screen.
    ///
    /// Waits while a selector or other modal is open, and until a render
    /// has measured the viewport, so `go_to_source_line` can center the
    /// target. Returns true when it moved the cursor.
    pub fn apply_pending_start_line(&mut self) -> bool {
        if self.input_mode != InputMode::Normal
            || self.line_annotations.is_empty()
            || self.diff_state.viewport_height == 0
        {
            return false;
        }
        let Some(line) = self.pending_start_line.take() else {
            return false;
        };
        if let Some(path) = self.revision_draft_paths().first()
            && let Some(idx) = self
                .diff_files
                .iter()
                .position(|file| file.display_path() == path)
        {
            self.jump_to_file(idx);
        }
        self.go_to_source_line(line, LineSide::New);
        true
    }

    pub fn go_to_source_line(&mut self, target_lineno: u32, side: LineSide) {
        let current_file = self.diff_state.current_file_idx;
        // A collapsed file has no line rows to land on, so open it first,
        // the way a summary jump does. Reviewed files stay shut.
        let reviewed = self
            .diff_files
            .get(current_file)
            .is_some_and(|file| self.session.is_diff_reviewed(file));
        if !reviewed && self.reveal_file_if_collapsed(current_file) {
            self.rebuild_annotations();
        }
        let mut result = self.find_source_line_in_diff(target_lineno, side);
        let side_label = match side {
            LineSide::New => "",
            LineSide::Old => " (old)",
        };

        // If the line isn't already annotated, see whether it falls inside a
        // collapsed (or partially collapsed) gap between hunks. If so, expand
        // *toward* the target from whichever side the cursor is on: cursor
        // above the gap expands `Down` from the previous hunk, cursor at or
        // below the gap expands `Up` from the next hunk. Either way the
        // unreached half of the gap stays collapsed behind an expander.
        if !matches!(result, FindSourceLineResult::Exact(_))
            && let Some(gap_id) = self.find_gap_containing_lineno(current_file, target_lineno, side)
            && !self.gap_is_hidden(&gap_id)
        {
            let (direction, limit) = self.expand_plan_to_reach(&gap_id, target_lineno, side);
            if let Err(e) = self.expand_gap(gap_id, direction, limit) {
                self.set_error(format!("Expand failed: {e}"));
                return;
            }
            result = self.find_source_line_in_diff(target_lineno, side);
        }

        match result {
            FindSourceLineResult::Exact(idx) | FindSourceLineResult::Nearest(idx) => {
                self.diff_state.cursor_line = idx;
                self.ensure_cursor_visible();
                self.center_cursor();
                self.update_current_file_from_cursor();
                if matches!(result, FindSourceLineResult::Nearest(_)) {
                    self.set_message(format!(
                        "Line {target_lineno}{side_label} not in diff, jumped to nearest"
                    ));
                }
            }
            FindSourceLineResult::NotFound => {
                self.set_warning(format!(
                    "Line {target_lineno}{side_label} not found in current file"
                ));
            }
        }
    }

    /// The annotation of the current file whose line number on `side` is
    /// `target_lineno` or, failing that, nearest to it (the first one on a tie).
    /// Revealed context lines count too.
    pub(in crate::app) fn find_source_line_in_diff(
        &self,
        target_lineno: u32,
        side: LineSide,
    ) -> FindSourceLineResult {
        let current_file = self.diff_state.current_file_idx;
        let mut best: Option<(usize, u32)> = None;

        for (idx, annotation) in self.line_annotations.iter().enumerate() {
            let (file_idx, candidate) = match annotation {
                AnnotatedLine::DiffLine {
                    file_idx,
                    old_lineno,
                    new_lineno,
                    ..
                }
                | AnnotatedLine::SideBySideLine {
                    file_idx,
                    old_lineno,
                    new_lineno,
                    ..
                } => {
                    let c = match side {
                        LineSide::New => *new_lineno,
                        LineSide::Old => *old_lineno,
                    };
                    (*file_idx, c)
                }
                AnnotatedLine::ExpandedContext { gap_id, line_idx } => {
                    let Some(line) = self.get_expanded_line(gap_id, *line_idx) else {
                        continue;
                    };
                    let c = match side {
                        LineSide::New => line.new_lineno,
                        LineSide::Old => line.old_lineno,
                    };
                    (gap_id.file_idx, c)
                }
                _ => continue,
            };
            if file_idx != current_file {
                continue;
            }
            if let Some(ln) = candidate {
                let dist = ln.abs_diff(target_lineno);
                if dist == 0 {
                    return FindSourceLineResult::Exact(idx);
                }
                if best.is_none() || dist < best.unwrap().1 {
                    best = Some((idx, dist));
                }
            }
        }

        match best {
            Some((idx, _)) => FindSourceLineResult::Nearest(idx),
            None => FindSourceLineResult::NotFound,
        }
    }

    pub fn diff_annotation_at_screen_row(&self, screen_row: u16) -> Option<usize> {
        let inner = self.diff_inner_area?;
        if screen_row < inner.y || screen_row >= inner.y + inner.height {
            return None;
        }
        let rel = (screen_row - inner.y) as usize;
        self.diff_row_to_annotation.get(rel).copied()
    }

    /// Syncs `current_file_idx` so the file list selection follows when the
    /// new cursor lands on an annotation belonging to a file.
    pub fn move_cursor_to_annotation(&mut self, idx: usize) {
        if idx >= self.line_annotations.len() {
            return;
        }
        self.diff_state.cursor_line = idx;
        if let Some(file_idx) = annotation_file_idx(&self.line_annotations[idx]) {
            self.diff_state.current_file_idx = file_idx;
        }
        let viewport = self.diff_state.viewport_height.max(1);
        if idx < self.diff_state.scroll_offset {
            self.diff_state.scroll_offset = idx;
        } else {
            let bottom_start = self.scroll_offset_for_rows_above(
                idx,
                viewport.saturating_sub(annotation_row_height(self, idx)),
            );
            if self.diff_state.scroll_offset < bottom_start {
                self.diff_state.scroll_offset = bottom_start;
            }
        }
    }

    /// In SBS, picks Old or New per `side`; `None` when that pane is empty on
    /// the row. Unified diff rows ignore `side`.
    pub fn content_for_side(&self, ann_idx: usize, side: LineSide) -> Option<&str> {
        self.diff_line_for_side(ann_idx, side)
            .map(|line| line.content.as_str())
    }

    pub(in crate::app) fn diff_line_for_side(
        &self,
        ann_idx: usize,
        side: LineSide,
    ) -> Option<&DiffLine> {
        let ann = self.line_annotations.get(ann_idx)?;
        match ann {
            AnnotatedLine::DiffLine {
                file_idx,
                hunk_idx,
                line_idx,
                ..
            } => {
                let line = self
                    .diff_files
                    .get(*file_idx)?
                    .hunks
                    .get(*hunk_idx)?
                    .lines
                    .get(*line_idx)?;
                Some(line)
            }
            AnnotatedLine::SideBySideLine {
                file_idx,
                hunk_idx,
                del_line_idx,
                add_line_idx,
                ..
            } => {
                let hunk = self.diff_files.get(*file_idx)?.hunks.get(*hunk_idx)?;
                let add = add_line_idx.and_then(|i| hunk.lines.get(i));
                let del = del_line_idx.and_then(|i| hunk.lines.get(i));
                match side {
                    LineSide::New => add,
                    LineSide::Old => del,
                }
            }
            AnnotatedLine::ExpandedContext { gap_id, line_idx } => {
                self.get_expanded_line(gap_id, *line_idx)
            }
            _ => None,
        }
    }

    /// For annotations rendered outside the content gutter (hunk headers,
    /// file headers): returns a clean copy text. The selection's char range
    /// is meaningless for these — they're emitted whole or not at all.
    pub(in crate::app) fn atomic_text_for_annotation(&self, ann_idx: usize) -> Option<String> {
        match self.line_annotations.get(ann_idx)? {
            AnnotatedLine::HunkHeader { file_idx, hunk_idx } => {
                let hunk = self.diff_files.get(*file_idx)?.hunks.get(*hunk_idx)?;
                Some(hunk.header.clone())
            }
            AnnotatedLine::FileHeader { file_idx } => {
                let file = self.diff_files.get(*file_idx)?;
                if file.is_commit_message {
                    Some(file.display_path().display().to_string())
                } else {
                    Some(format!(
                        "{} [{}]",
                        file.display_path().display(),
                        file.status.as_char()
                    ))
                }
            }
            _ => None,
        }
    }

    pub fn lineno_width(&self) -> usize {
        let hunk_max = self
            .diff_files
            .iter()
            .map(|f| f.max_lineno())
            .max()
            .unwrap_or(0);
        let cache_max = self
            .file_line_count_cache
            .values()
            .copied()
            .max()
            .unwrap_or(0);
        let relative_max = if self.relative_line_numbers {
            self.line_annotations.len().saturating_sub(1) as u32
        } else {
            0
        };
        lineno_width(hunk_max.max(cache_max).max(relative_max))
    }

    /// Columns the diff is scrolled right. Wrapped rows do not scroll.
    fn horizontal_pan(&self) -> usize {
        if self.diff_state.wrap_lines {
            0
        } else {
            self.diff_state.scroll_x
        }
    }

    /// Columns of the unified line-number gutter scrolled out of view. All of
    /// it scrolls with the text except the cursor marker in its first column.
    /// Side-by-side gutters stay put.
    fn panned_gutter(&self, gutter: u16) -> u16 {
        let scrollable = usize::from(gutter.saturating_sub(1));
        self.horizontal_pan().min(scrollable) as u16
    }

    /// Columns of a diff line's text scrolled out of view.
    fn panned_content(&self) -> usize {
        if self.horizontal_pan() == 0 {
            return 0;
        }
        let gutter = match self.diff_view_mode {
            DiffViewMode::Unified => self.panned_gutter(unified_gutter(self.lineno_width())),
            DiffViewMode::SideBySide => 0,
        };
        self.horizontal_pan() - usize::from(gutter)
    }

    /// Whether the annotation at `idx` is a side-by-side commit-message row:
    /// these render full-width (no split into Old/New columns), so selection
    /// paint and hit-testing use the whole pane instead of the half-pane
    /// geometry a regular side-by-side row would.
    pub(crate) fn sbs_commit_message_at(&self, idx: usize) -> bool {
        if self.diff_view_mode != DiffViewMode::SideBySide {
            return false;
        }
        match self.line_annotations.get(idx) {
            Some(AnnotatedLine::SideBySideLine { file_idx, .. }) => self
                .diff_files
                .get(*file_idx)
                .is_some_and(|f| f.is_commit_message),
            _ => false,
        }
    }

    /// Full-pane geometry for visual row `which_row` of a side-by-side
    /// commit-message line. Unwrapped rows keep the 1-column indicator fixed
    /// and consume the 2-space indent first when panning horizontally (matching
    /// `apply_horizontal_scroll`); wrapped rows start at column 3 on row 0 and
    /// at column 0 on continuation rows, matching `wrap_spans`.
    pub(crate) fn sbs_commit_message_row_geometry(
        &self,
        inner: ratatui::layout::Rect,
        which_row: usize,
    ) -> PaneGeom {
        const COMMIT_MSG_LEAD: u16 = 3; // indicator(1) + two-space indent(2)
        let lead = if self.diff_state.wrap_lines {
            if which_row == 0 { COMMIT_MSG_LEAD } else { 0 }
        } else {
            1 + 2u16.saturating_sub(self.diff_state.scroll_x.min(2) as u16)
        };
        let width = inner.width.saturating_sub(lead);
        PaneGeom {
            content_x_start: inner.x + lead,
            content_x_end: inner.x + lead + width,
            content_width: width as usize,
        }
    }

    /// Per-visual-row character ranges for a side-by-side commit-message line.
    /// Matches `apply_horizontal_scroll` (indicator fixed, 2-space indent panned
    /// first) when unwrapped, and delegates to `wrap_spans` (word-wrap aware)
    /// when wrapped so selection and hit-testing match rendered cells identically.
    pub(crate) fn sbs_commit_message_row_ranges(
        &self,
        content: &str,
        inner_width: usize,
    ) -> Vec<(usize, usize)> {
        let total = content.chars().count();
        if !self.diff_state.wrap_lines {
            let char_at = |col| crate::ui::text_utils::char_at_col(content, (0, total), col);
            let lead_left = 1 + 2usize.saturating_sub(self.diff_state.scroll_x.min(2));
            let first_col = self.diff_state.scroll_x.saturating_sub(2);
            let visible_w = inner_width.saturating_sub(lead_left);
            return vec![(char_at(first_col), char_at(first_col + visible_w))];
        }
        if inner_width == 0 {
            return vec![(0, 0)];
        }
        let spans = [
            ratatui::text::Span::raw("   "),
            ratatui::text::Span::raw(content),
        ];
        let wrapped = crate::ui::text_utils::wrap_spans(&spans, inner_width);
        let mut ranges = Vec::with_capacity(wrapped.len());
        let mut offset = 0usize;
        for (row_idx, row_spans) in wrapped.into_iter().enumerate() {
            let mut row_chars: usize = row_spans.iter().map(|s| s.content.chars().count()).sum();
            if row_idx == 0 {
                row_chars = row_chars.saturating_sub(3);
            }
            let end = (offset + row_chars).min(total);
            ranges.push((offset, end));
            offset = end;
        }
        if ranges.is_empty() {
            ranges.push((0, total));
        }
        ranges
    }

    pub fn pane_geometry(&self, inner: ratatui::layout::Rect, side: LineSide) -> PaneGeom {
        let w = self.lineno_width();
        match self.diff_view_mode {
            DiffViewMode::Unified => {
                let gutter = unified_gutter(w) - self.panned_gutter(unified_gutter(w));
                let content_width = (inner.width as usize).saturating_sub(gutter as usize);
                PaneGeom {
                    content_x_start: inner.x + gutter,
                    content_x_end: inner.x + inner.width,
                    content_width,
                }
            }
            DiffViewMode::SideBySide => {
                let overhead = sbs_overhead(w);
                let left_gutter = sbs_left_gutter(w);
                let half_w = (inner.width.saturating_sub(overhead) / 2) as usize;
                match side {
                    LineSide::Old => PaneGeom {
                        content_x_start: inner.x + left_gutter,
                        content_x_end: inner.x + left_gutter + half_w as u16,
                        content_width: half_w,
                    },
                    LineSide::New => {
                        let start = inner.x + overhead + half_w as u16;
                        PaneGeom {
                            content_x_start: start,
                            content_x_end: start + half_w as u16,
                            content_width: half_w,
                        }
                    }
                }
            }
        }
    }

    /// Char range `[start, end)` of `content` on each row of a pane
    /// `content_width` cells wide. Unwrapped content is one row holding the
    /// characters in view.
    pub(crate) fn content_row_char_ranges(
        &self,
        content: &str,
        content_width: usize,
    ) -> Vec<(usize, usize)> {
        if !self.diff_state.wrap_lines {
            let total = content.chars().count();
            let char_at = |col| crate::ui::text_utils::char_at_col(content, (0, total), col);
            let first_col = self.panned_content();
            return vec![(char_at(first_col), char_at(first_col + content_width))];
        }
        let rows_start_at_content =
            self.diff_view_mode == DiffViewMode::SideBySide || self.wrap_style == WrapStyle::Gutter;
        if rows_start_at_content {
            return crate::ui::text_utils::wrapped_row_char_ranges(content, content_width);
        }
        // Flow-wrapped unified rows also span the gutter, so they keep this
        // fixed-width approximation.
        crate::ui::text_utils::fixed_width_row_char_ranges(content, content_width)
    }

    pub fn side_at_x(
        &self,
        inner: ratatui::layout::Rect,
        x: u16,
        ann_default: LineSide,
    ) -> LineSide {
        let w = self.lineno_width();
        match self.diff_view_mode {
            DiffViewMode::Unified => ann_default,
            DiffViewMode::SideBySide => {
                let half_w = inner.width.saturating_sub(sbs_overhead(w)) / 2;
                let divider = inner.x + sbs_left_gutter(w) + half_w;
                if x < divider {
                    LineSide::Old
                } else {
                    LineSide::New
                }
            }
        }
    }

    pub fn cell_to_sel_point(&self, screen_col: u16, screen_row: u16) -> Option<SelPoint> {
        let idx = self.diff_annotation_at_screen_row(screen_row)?;
        let inner = self.diff_inner_area?;
        let ann = self.line_annotations.get(idx)?;
        // Commit-message SBS rows are full-width prose; the side split would
        // place clicks on the message's left half into the Old column (whose
        // content_for_side is `None`), returning offset 0.
        let side = if self.sbs_commit_message_at(idx) {
            LineSide::New
        } else {
            self.side_at_x(inner, screen_col, annotation_side_default(ann))
        };

        let zero_point = SelPoint {
            annotation_idx: idx,
            char_offset: 0,
            side,
        };
        let Some(content) = self.content_for_side(idx, side) else {
            return Some(zero_point);
        };
        let rel = (screen_row - inner.y) as usize;
        let mut walker = rel;
        while walker > 0 && self.diff_row_to_annotation.get(walker - 1).copied() == Some(idx) {
            walker -= 1;
        }
        let which_row = rel - walker;

        let is_sbs_cm = self.sbs_commit_message_at(idx);
        let geom = if is_sbs_cm {
            self.sbs_commit_message_row_geometry(inner, which_row)
        } else {
            self.pane_geometry(inner, side)
        };
        if geom.content_width == 0 {
            return Some(zero_point);
        }
        let last_col = geom.content_x_end.saturating_sub(1);
        let col = screen_col.clamp(geom.content_x_start, last_col);
        let col_in_row = (col - geom.content_x_start) as usize;

        let total_chars = content.chars().count();
        // Unwrapped, count from the start of the line: a wide character cut by
        // the pane's edge has fewer cells in view than its width.
        let (row, col) = if self.diff_state.wrap_lines {
            let ranges = if is_sbs_cm {
                self.sbs_commit_message_row_ranges(content, inner.width as usize)
            } else {
                self.content_row_char_ranges(content, geom.content_width)
            };
            let row = ranges
                .get(which_row)
                .copied()
                .unwrap_or((total_chars, total_chars));
            (row, col_in_row)
        } else if is_sbs_cm {
            (
                (0, total_chars),
                self.diff_state.scroll_x.saturating_sub(2) + col_in_row,
            )
        } else {
            ((0, total_chars), self.panned_content() + col_in_row)
        };
        let char_offset = crate::ui::text_utils::char_at_col(content, row, col);
        Some(SelPoint {
            annotation_idx: idx,
            char_offset,
            side,
        })
    }

    /// Mirrors `ensure_cursor_visible`'s notion of visibility (uses the
    /// renderer's `visible_line_count` when present so wrapping is honored).
    pub fn is_cursor_visible(&self) -> bool {
        let visible = if self.diff_state.visible_line_count > 0 {
            self.diff_state.visible_line_count
        } else {
            self.diff_state.viewport_height.max(1)
        };
        let cursor = self.diff_state.cursor_line;
        cursor >= self.diff_state.scroll_offset && cursor < self.diff_state.scroll_offset + visible
    }

    pub fn jump_to_file(&mut self, idx: usize) {
        use std::path::Path;

        if idx < self.diff_files.len() {
            // Deliberate jump cancels any in-flight two-press walk arming.
            self.primed_walk_next = false;
            self.primed_walk_prev = false;
            self.down_released_since_arm = false;
            self.up_released_since_arm = false;
            self.diff_state.current_file_idx = idx;
            self.diff_state.cursor_line = if self.is_single_file_view {
                self.review_comments_render_height()
            } else {
                self.calculate_file_scroll_offset(idx)
            };
            self.diff_state.cursor_line = skip_decoration_forward(
                &self.line_annotations,
                self.diff_state.cursor_line,
                self.line_annotations.len().saturating_sub(1),
            );
            // The new selection changes the single-file layout.
            if self.is_single_file_view {
                self.rebuild_annotations();
            }
            let max_scroll = self.max_scroll_offset();
            self.diff_state.scroll_offset = self.diff_state.cursor_line.min(max_scroll);

            self.cursor_tree_selection = None;
            let file_path = self.diff_files[idx].display_path().clone();
            let mut current = file_path.parent();
            while let Some(parent) = current {
                if parent != Path::new("") {
                    self.expanded_dirs
                        .insert(parent.to_string_lossy().to_string());
                }
                current = parent.parent();
            }

            if let Some(tree_idx) = self.file_idx_to_tree_idx(idx) {
                self.file_list_state.select(tree_idx);
            }
        }
    }

    pub fn jump_to_bottom(&mut self) {
        let max_line = self.max_cursor_line();
        self.diff_state.cursor_line = max_line;
        // Position so the last navigable line is at the bottom of the viewport
        let viewport = self.diff_state.viewport_height.max(1);
        self.diff_state.scroll_offset = self.scroll_offset_for_rows_above(
            max_line,
            viewport.saturating_sub(annotation_row_height(self, max_line)),
        );
        self.update_current_file_from_cursor();
    }

    fn first_visible_file_idx(&self) -> Option<usize> {
        (0..self.diff_files.len()).find(|&idx| self.file_idx_passes_filter(idx))
    }

    pub fn jump_to_top(&mut self) {
        if self.is_single_file_view {
            let idx = self.diff_state.current_file_idx;
            if idx < self.diff_files.len() && self.file_idx_passes_filter(idx) {
                self.jump_to_file(idx);
                return;
            }
        }
        if let Some(first_idx) = self.first_visible_file_idx() {
            self.jump_to_file(first_idx);
        } else {
            self.diff_state.cursor_line = 0;
            self.diff_state.scroll_offset = 0;
        }
    }

    pub fn next_file(&mut self) {
        if self.diff_state.cursor_line < self.review_comments_render_height() {
            if let Some(first_idx) = self.first_visible_file_idx() {
                self.jump_to_file(first_idx);
                self.align_after_file_jump();
            }
            return;
        }
        let visible_items = self.build_visible_items();
        let current_file_idx = self.diff_state.current_file_idx;

        for item in &visible_items {
            if let FileTreeItem::File { file_idx, .. } = item
                && *file_idx > current_file_idx
            {
                self.jump_to_file(*file_idx);
                self.align_after_file_jump();
                return;
            }
        }
    }

    pub fn prev_file(&mut self) {
        let visible_items = self.build_visible_items();
        let current_file_idx = self.diff_state.current_file_idx;

        for item in visible_items.iter().rev() {
            if let FileTreeItem::File { file_idx, .. } = item
                && *file_idx < current_file_idx
            {
                self.jump_to_file(*file_idx);
                self.align_after_file_jump();
                return;
            }
        }
    }

    pub(in crate::app) fn file_idx_to_tree_idx(&self, target_file_idx: usize) -> Option<usize> {
        let visible_items = self.build_visible_items();
        for (tree_idx, item) in visible_items.iter().enumerate() {
            if let FileTreeItem::File { file_idx, .. } = item
                && *file_idx == target_file_idx
            {
                return Some(tree_idx);
            }
        }
        None
    }

    #[cfg(test)]
    pub(in crate::app) fn hunk_positions(&self) -> Vec<usize> {
        self.navigation_index.hunk_rows.clone()
    }

    pub fn next_hunk(&mut self) {
        // Hunk navigation is a deliberate move, not a continuation of a
        // boundary walk. Clear any in-flight cursor-walk arming.
        self.primed_walk_next = false;
        self.primed_walk_prev = false;
        self.down_released_since_arm = false;
        self.up_released_since_arm = false;
        let rows = &self.navigation_index.hunk_rows;
        let next = rows.partition_point(|&row| row <= self.diff_state.cursor_line);
        if let Some(&pos) = rows.get(next) {
            self.diff_state.cursor_line = pos;
            self.align_after_jump();
            self.update_current_file_from_cursor();
            return;
        }
        // No further hunks in the current frame. Single-file view crosses
        // into the next file's first hunk so `]` can step the codebase
        // hunk-by-hunk without breaking on file boundaries.
        if self.is_single_file_view {
            // Step over files hidden by a file-tree filter: they render
            // nothing, so landing on one would show an empty pane.
            let next_idx = ((self.diff_state.current_file_idx + 1)..self.diff_files.len())
                .find(|&idx| self.file_idx_passes_filter(idx));
            if let Some(next_idx) = next_idx {
                self.jump_to_file(next_idx);
                if let Some(&first) = self.navigation_index.hunk_rows.first() {
                    self.diff_state.cursor_line = first;
                    self.align_after_jump();
                    self.update_current_file_from_cursor();
                }
            }
        }
    }

    pub fn prev_hunk(&mut self) {
        self.primed_walk_next = false;
        self.primed_walk_prev = false;
        self.down_released_since_arm = false;
        self.up_released_since_arm = false;
        let rows = &self.navigation_index.hunk_rows;
        let next = rows.partition_point(|&row| row < self.diff_state.cursor_line);
        if let Some(prev) = next.checked_sub(1) {
            self.diff_state.cursor_line = rows[prev];
            self.align_after_jump();
            self.update_current_file_from_cursor();
            return;
        }
        // Symmetric to next_hunk: in single-file view, fall through to the
        // previous file's last hunk so `[` keeps stepping backward across
        // files.
        if self.is_single_file_view
            && let Some(prev_idx) = (0..self.diff_state.current_file_idx)
                .rev()
                .find(|&idx| self.file_idx_passes_filter(idx))
        {
            self.jump_to_file(prev_idx);
            if let Some(&last) = self.navigation_index.hunk_rows.last() {
                self.diff_state.cursor_line = last;
                self.align_after_jump();
                self.update_current_file_from_cursor();
                return;
            }
        }
        self.diff_state.cursor_line = 0;
        self.align_after_jump();
        self.update_current_file_from_cursor();
    }

    pub(in crate::app) fn calculate_file_scroll_offset(&self, file_idx: usize) -> usize {
        let layout = &self.navigation_index;
        if !layout.valid {
            // Sorting can restore the cursor before the new annotations exist.
            return self.review_comments_render_height()
                + self
                    .diff_files
                    .iter()
                    .take(file_idx)
                    .enumerate()
                    .map(|(i, file)| self.effective_file_height(i, file))
                    .sum::<usize>();
        }
        let offsets = &layout.file_start_offsets;
        let next = offsets.partition_point(|&(_, idx)| idx < file_idx);
        offsets
            .get(next)
            .map_or(layout.total_diff_lines, |&(row, _)| row)
            + self.review_comment_input_height()
    }

    pub(in crate::app) fn snap_single_file_view_start(&mut self) {
        let start = self.calculate_file_scroll_offset(self.diff_state.current_file_idx);
        self.diff_state.scroll_offset = start;
        self.diff_state.cursor_line = start;
    }

    pub(in crate::app) fn review_comments_section_height(&self) -> usize {
        // The header line must follow the render gate exactly (multi-file
        // view + non-empty section). See the guards in
        // `src/ui/diff_unified.rs` and `src/ui/diff_side_by_side.rs`.
        let mut height = if self.show_review_comments_header() {
            1
        } else {
            0
        };
        for summary in &self.forge_review_summaries {
            height += crate::forge::remote_comments::summary_display_lines(summary);
        }
        for comment in &self.session.review_comments {
            height += Self::comment_display_lines(comment, self.diff_state.viewport_width);
        }
        // Review-level remote threads (line: None) — must mirror the filter
        // in `rebuild_annotations` or scroll offsets fall out of sync.
        {
            use crate::forge::remote_comments::{PrCommentsVisibility, thread_display_lines};
            let visibility = self.session.remote_comments_visibility;
            if !matches!(visibility, PrCommentsVisibility::Hide) {
                for thread in &self.forge_review_threads {
                    if thread.line.is_some() {
                        continue;
                    }
                    if visibility.render_decision(thread).is_none() {
                        continue;
                    }
                    height += thread_display_lines(thread);
                }
            }
        }
        height + self.review_comment_input_height()
    }

    /// The inline review-level editor is inserted by the renderer.
    fn review_comment_input_height(&self) -> usize {
        if self.input_mode == InputMode::Comment
            && self.comment_is_review_level
            && self.editing_comment_id.is_none()
        {
            3 // Header + one content line + footer
        } else {
            0
        }
    }

    pub(in crate::app) fn review_comments_render_height(&self) -> usize {
        self.issue_comments_start_line()
            + crate::ui::pr_info_panel::issue_comments_render_height(self)
    }

    pub(crate) fn issue_comments_start_line(&self) -> usize {
        crate::ui::pr_info_panel::pr_info_render_height(self)
            + self.review_comments_section_height()
    }

    /// Rows a drawn gap of `gap` lines takes: its expanded lines plus the
    /// `stubs` for the rest.
    fn gap_render_height(&self, gap_id: &GapId, gap: usize, stubs: GapStubs) -> usize {
        let expanded = self.expanded_top.get(gap_id).map_or(0, Vec::len)
            + self.expanded_bottom.get(gap_id).map_or(0, Vec::len);
        expanded + stubs.rows(gap.saturating_sub(expanded)).len()
    }

    pub(in crate::app) fn file_render_height(&self, file_idx: usize, file: &DiffFile) -> usize {
        // Filtered out: renders nothing, so it must occupy no render lines or
        // every cumulative offset below it would drift.
        if !self.file_passes_filter(file) {
            return 0;
        }
        if self.should_collapse_file(file_idx) {
            return 1; // collapsed: header only
        }
        1 + self.file_render_body_height(file_idx, file) // header + body
    }

    /// File body height in lines (comments + content + trailing spacing),
    /// excluding the file header and ignoring the reviewed-collapse
    /// short-circuit. Used by `effective_file_height` to size the body of
    /// the focused file in single-file view, where the header is hidden
    /// and reviewed files render the body under a banner.
    fn file_render_body_height(&self, file_idx: usize, file: &DiffFile) -> usize {
        let path = file.display_path();

        let spacing_lines = 1; // Trailing blank or "next file" hint
        let mut content_lines = 0;
        let mut comment_lines = 0;

        // Pre-aggregate remote-thread rows by (line, side) for this file. Must
        // mirror the filter/anchor logic in build_remote_thread_index — the
        // rebuild_annotations renderer uses the same filter, and the two must
        // emit identical row counts or scroll math goes out of sync.
        let remote_thread_rows: HashMap<(u32, LineSide), usize> = {
            use crate::forge::remote_comments::{RemoteCommentSide, thread_display_lines};
            let mut map: HashMap<(u32, LineSide), usize> = HashMap::new();
            let path_str = path.to_string_lossy();
            let visibility = self.session.remote_comments_visibility;
            for thread in &self.forge_review_threads {
                if thread.path != *path_str {
                    continue;
                }
                if visibility.render_decision(thread).is_none() {
                    continue;
                }
                let Some(line) = thread.line else { continue };
                let side = match thread.side {
                    RemoteCommentSide::Right => LineSide::New,
                    RemoteCommentSide::Left => LineSide::Old,
                };
                *map.entry((line, side)).or_default() += thread_display_lines(thread);
            }
            map
        };

        // Commit-selection filter — must mirror rebuild_annotations and
        // both renderers exactly, or total_lines() disagrees with
        // line_annotations.len() and scroll/cursor math drifts.
        let commit_set = self.selected_commit_set();

        if let Some(review) = self.session.files.get(path) {
            for comment in &review.file_comments {
                if !Self::comment_visible_with(comment, commit_set.as_ref()) {
                    continue;
                }
                comment_lines +=
                    Self::comment_display_lines(comment, self.diff_state.viewport_width);
            }
        }

        // Remote threads with no hunk row render under the file header.
        for thread_idx in self.remote_threads_outside_hunks(file) {
            comment_lines += crate::forge::remote_comments::thread_display_lines(
                &self.forge_review_threads[thread_idx],
            );
        }

        if file.is_binary || file.hunks.is_empty() {
            content_lines = 1;
        } else {
            let line_comments = self.session.files.get(path).map(|r| &r.line_comments);

            for (hunk_idx, hunk) in file.hunks.iter().enumerate() {
                // Calculate gap before this hunk
                let prev_hunk = if hunk_idx > 0 {
                    file.hunks.get(hunk_idx - 1)
                } else {
                    None
                };
                let gap = gap_before_hunk(prev_hunk, hunk);

                let gap_id = GapId { file_idx, hunk_idx };

                if gap > 0
                    && let Some(stubs) = self.gap_stubs(&gap_id)
                {
                    content_lines += self.gap_render_height(&gap_id, gap as usize, stubs);
                }

                // Hunk header + diff lines
                content_lines += 1; // Hunk header
                if self.should_collapse_hunk(file_idx, hunk_idx) {
                    continue;
                }

                // Count diff lines based on view mode
                match self.diff_view_mode {
                    DiffViewMode::Unified => {
                        for diff_line in &hunk.lines {
                            content_lines += 1;

                            if let Some(line_comments) = line_comments {
                                if let Some(old_ln) = diff_line.old_lineno
                                    && let Some(comments) = line_comments.get(&old_ln)
                                {
                                    for comment in comments {
                                        if comment.side == Some(LineSide::Old)
                                            && Self::comment_visible_with(
                                                comment,
                                                commit_set.as_ref(),
                                            )
                                        {
                                            comment_lines += Self::comment_display_lines(
                                                comment,
                                                self.diff_state.viewport_width,
                                            );
                                        }
                                    }
                                }

                                if let Some(new_ln) = diff_line.new_lineno
                                    && let Some(comments) = line_comments.get(&new_ln)
                                {
                                    for comment in comments {
                                        if comment.side != Some(LineSide::Old)
                                            && Self::comment_visible_with(
                                                comment,
                                                commit_set.as_ref(),
                                            )
                                        {
                                            comment_lines += Self::comment_display_lines(
                                                comment,
                                                self.diff_state.viewport_width,
                                            );
                                        }
                                    }
                                }
                            }

                            if let Some(old_ln) = diff_line.old_lineno {
                                comment_lines += remote_thread_rows
                                    .get(&(old_ln, LineSide::Old))
                                    .copied()
                                    .unwrap_or(0);
                            }
                            if let Some(new_ln) = diff_line.new_lineno {
                                comment_lines += remote_thread_rows
                                    .get(&(new_ln, LineSide::New))
                                    .copied()
                                    .unwrap_or(0);
                            }
                        }
                    }
                    DiffViewMode::SideBySide => {
                        use crate::model::LineOrigin;
                        // Side-by-side mode: pair deletions with following additions
                        let lines = &hunk.lines;
                        let mut i = 0;
                        while i < lines.len() {
                            let diff_line = &lines[i];

                            match diff_line.origin {
                                LineOrigin::Context => {
                                    content_lines += 1;

                                    // Comments for context line (both sides)
                                    for (line_no, side) in [
                                        (diff_line.old_lineno, LineSide::Old),
                                        (diff_line.new_lineno, LineSide::New),
                                    ] {
                                        let Some(ln) = line_no else { continue };
                                        if let Some(comments) =
                                            line_comments.and_then(|lc| lc.get(&ln))
                                        {
                                            for comment in comments {
                                                let matches_side = if side == LineSide::Old {
                                                    comment.side == Some(LineSide::Old)
                                                } else {
                                                    comment.side != Some(LineSide::Old)
                                                };
                                                if matches_side
                                                    && Self::comment_visible_with(
                                                        comment,
                                                        commit_set.as_ref(),
                                                    )
                                                {
                                                    comment_lines += Self::comment_display_lines(
                                                        comment,
                                                        self.diff_state.viewport_width,
                                                    );
                                                }
                                            }
                                        }
                                        comment_lines += remote_thread_rows
                                            .get(&(ln, side))
                                            .copied()
                                            .unwrap_or(0);
                                    }
                                    i += 1;
                                }
                                LineOrigin::Deletion => {
                                    let del_start = i;
                                    let (del_end, add_end) = Self::change_run_ends(lines, i);
                                    let add_start = del_end;
                                    let del_count = del_end - del_start;
                                    let add_count = add_end - add_start;
                                    // Paired lines use max of the two counts
                                    content_lines += del_count.max(add_count);

                                    // Count comments for all deletions and additions in this pair
                                    if let Some(line_comments) = line_comments {
                                        for line in &lines[del_start..del_end] {
                                            if let Some(old_ln) = line.old_lineno
                                                && let Some(comments) = line_comments.get(&old_ln)
                                            {
                                                for comment in comments {
                                                    if comment.side == Some(LineSide::Old)
                                                        && Self::comment_visible_with(
                                                            comment,
                                                            commit_set.as_ref(),
                                                        )
                                                    {
                                                        comment_lines +=
                                                            Self::comment_display_lines(
                                                                comment,
                                                                self.diff_state.viewport_width,
                                                            );
                                                    }
                                                }
                                            }
                                        }

                                        for line in &lines[add_start..add_end] {
                                            if let Some(new_ln) = line.new_lineno
                                                && let Some(comments) = line_comments.get(&new_ln)
                                            {
                                                for comment in comments {
                                                    if comment.side != Some(LineSide::Old)
                                                        && Self::comment_visible_with(
                                                            comment,
                                                            commit_set.as_ref(),
                                                        )
                                                    {
                                                        comment_lines +=
                                                            Self::comment_display_lines(
                                                                comment,
                                                                self.diff_state.viewport_width,
                                                            );
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    for line in &lines[del_start..del_end] {
                                        if let Some(old_ln) = line.old_lineno {
                                            comment_lines += remote_thread_rows
                                                .get(&(old_ln, LineSide::Old))
                                                .copied()
                                                .unwrap_or(0);
                                        }
                                    }
                                    for line in &lines[add_start..add_end] {
                                        if let Some(new_ln) = line.new_lineno {
                                            comment_lines += remote_thread_rows
                                                .get(&(new_ln, LineSide::New))
                                                .copied()
                                                .unwrap_or(0);
                                        }
                                    }

                                    i = add_end;
                                }
                                LineOrigin::Addition => {
                                    // Standalone addition (not following deletions)
                                    content_lines += 1;

                                    if let Some(line_comments) = line_comments
                                        && let Some(new_ln) = diff_line.new_lineno
                                        && let Some(comments) = line_comments.get(&new_ln)
                                    {
                                        for comment in comments {
                                            if comment.side != Some(LineSide::Old)
                                                && Self::comment_visible_with(
                                                    comment,
                                                    commit_set.as_ref(),
                                                )
                                            {
                                                comment_lines += Self::comment_display_lines(
                                                    comment,
                                                    self.diff_state.viewport_width,
                                                );
                                            }
                                        }
                                    }
                                    if let Some(new_ln) = diff_line.new_lineno {
                                        comment_lines += remote_thread_rows
                                            .get(&(new_ln, LineSide::New))
                                            .copied()
                                            .unwrap_or(0);
                                    }

                                    i += 1;
                                }
                            }
                        }
                    }
                }
            }

            // End-of-file gap (not for deleted files)
            if file.status != FileStatus::Deleted
                && let Some(last_hunk) = file.hunks.last()
                && let Some(&total) = self.file_line_count_cache.get(&file_idx)
            {
                let gap = eof_gap_after_hunk(last_hunk, total);
                if gap > 0 {
                    let eof_gap_id = GapId {
                        file_idx,
                        hunk_idx: file.hunks.len(),
                    };
                    if let Some(stubs) = self.gap_stubs(&eof_gap_id) {
                        content_lines += self.gap_render_height(&eof_gap_id, gap as usize, stubs);
                    }
                }
            }
        }

        comment_lines + content_lines + spacing_lines
    }

    /// Render-aware file height that knows about `is_single_file_view`.
    /// Multi-file view: same as `file_render_height`. Single-file view:
    /// non-current files return 0; the current file returns the body
    /// (no header) plus a 1-line banner when the file is reviewed.
    pub(in crate::app) fn effective_file_height(&self, file_idx: usize, file: &DiffFile) -> usize {
        if !self.is_single_file_view {
            return self.file_render_height(file_idx, file);
        }
        if file_idx != self.diff_state.current_file_idx {
            return 0;
        }
        if !self.file_passes_filter(file) {
            return 0;
        }
        let banner = if self.session.is_diff_reviewed(file) {
            1
        } else {
            0
        };
        banner + self.file_render_body_height(file_idx, file)
    }

    pub(in crate::app) fn update_current_file_from_cursor(&mut self) {
        // Single-file view renders one file at a time. `cursor_line` is
        // interpreted relative to that single file's content, so mapping
        // it back through cumulative-file-heights would wrongly resolve
        // every position to file 0. The "which file is visible" decision
        // is owned by `jump_to_file` / toggle / file-list-follow.
        if self.is_single_file_view {
            return;
        }
        if let Some(file_idx) = self.find_file_at_line(self.diff_state.cursor_line) {
            self.diff_state.current_file_idx = file_idx;
            // The same file and tree selection are common while walking rows.
            // Tree layout changes clear this memo. A manual selection change
            // still triggers the usual sync back to the cursor's file.
            if let Some(row) = self.file_list_state.list_state.selected()
                && self.cursor_tree_selection == Some((file_idx, row))
            {
                return;
            }
            self.ensure_valid_tree_selection();
            self.cursor_tree_selection = Some((file_idx, self.file_list_state.selected()));
        }
    }

    pub(in crate::app) fn find_file_at_line(&self, line: usize) -> Option<usize> {
        let last = self.diff_files.len().checked_sub(1)?;
        let layout = &self.navigation_index;
        let input_rows = self.review_comment_input_height();
        if !layout.valid {
            let mut cumulative = self.review_comments_render_height();
            if line < cumulative {
                return Some(0);
            }
            return Some(
                self.diff_files
                    .iter()
                    .enumerate()
                    .find(|&(i, file)| {
                        cumulative += self.effective_file_height(i, file);
                        line < cumulative
                    })
                    .map_or(last, |(i, _)| i),
            );
        }
        if line < layout.overview_rows + input_rows {
            return Some(0);
        }
        if line >= layout.total_diff_lines + input_rows {
            return Some(last);
        }
        let offsets = &layout.file_start_offsets;
        let next = offsets.partition_point(|&(row, _)| row <= line - input_rows);
        Some(offsets[next - 1].1)
    }

    pub fn total_lines(&self) -> usize {
        if self.navigation_index.valid {
            return self.navigation_index.total_diff_lines + self.review_comment_input_height();
        }
        self.review_comments_render_height()
            + self
                .diff_files
                .iter()
                .enumerate()
                .map(|(i, f)| self.effective_file_height(i, f))
                .sum::<usize>()
    }

    /// Last line the cursor can occupy. If the final annotation is a Spacing
    /// separator it is not navigable content and is excluded.
    pub fn max_cursor_line(&self) -> usize {
        let total = self.total_lines();
        if matches!(self.line_annotations.last(), Some(AnnotatedLine::Spacing)) {
            total.saturating_sub(2)
        } else {
            total.saturating_sub(1)
        }
    }

    /// Calculate the maximum scroll offset.
    ///
    /// Allows scrolling until the last line of content is at the top of the viewport.
    /// This permits empty space below content (e.g. when centering the cursor near EOF)
    /// while ensuring there is always at least one line of content visible at the top.
    pub fn max_scroll_offset(&self) -> usize {
        self.total_lines().saturating_sub(1)
    }

    /// Calculate the number of display lines a comment takes (header + content + footer).
    /// Uses viewport_width to account for pre-wrapped visual segments so the
    /// annotation count stays in sync with what format_comment_lines renders.
    pub(crate) fn comment_display_lines(comment: &Comment, viewport_width: usize) -> usize {
        crate::ui::comment_panel::comment_box_rows(&comment.content, viewport_width)
    }

    /// Update viewport_width and trigger annotation rebuild if it changed.
    /// Called from render functions when inner.width is computed — keeps
    /// line_annotations.len() in sync with the rendered Vec<Line>.
    pub fn sync_viewport_width(&mut self, new_width: usize) {
        if self.diff_state.viewport_width != new_width {
            self.diff_state.viewport_width = new_width;
            self.rebuild_annotations();
            if self.pending_single_file_view_start {
                self.pending_single_file_view_start = false;
                self.snap_single_file_view_start();
            }
        }
    }

    /// Returns the source line number and side at the current cursor position, if on a diff line
    pub fn get_line_at_cursor(&self) -> Option<(u32, LineSide)> {
        let target = self.diff_state.cursor_line;
        match self.line_annotations.get(target) {
            Some(AnnotatedLine::DiffLine {
                old_lineno,
                new_lineno,
                ..
            })
            | Some(AnnotatedLine::SideBySideLine {
                old_lineno,
                new_lineno,
                ..
            }) => Self::line_for_side(self.effective_cursor_side(), *old_lineno, *new_lineno),
            _ => None,
        }
    }

    /// The side the cursor effectively targets at its current line. In
    /// side-by-side view it follows `cursor_side`; in unified view there is one
    /// column, so `New` is preferred (falling back per line below). This is a
    /// *preference*; [`line_for_side`] clamps it to the sides the line offers.
    pub fn effective_cursor_side(&self) -> LineSide {
        if self.diff_view_mode == DiffViewMode::SideBySide {
            self.cursor_side
        } else {
            LineSide::New
        }
    }

    /// Resolve a `(lineno, side)` for a diff line given a preferred side,
    /// clamping to whichever side the line actually has. A pure addition has
    /// only `new_lineno`; a pure deletion only `old_lineno`; a context line has
    /// both, so the preference wins.
    fn line_for_side(
        prefer: LineSide,
        old_lineno: Option<u32>,
        new_lineno: Option<u32>,
    ) -> Option<(u32, LineSide)> {
        match prefer {
            LineSide::Old => old_lineno
                .map(|ln| (ln, LineSide::Old))
                .or_else(|| new_lineno.map(|ln| (ln, LineSide::New))),
            LineSide::New => new_lineno
                .map(|ln| (ln, LineSide::New))
                .or_else(|| old_lineno.map(|ln| (ln, LineSide::Old))),
        }
    }
}

impl App {
    /// Reset scroll/cursor state while keeping the user's wrap preference.
    pub(super) fn reset_diff_state(&mut self) {
        let wrap = self.diff_state.wrap_lines;
        self.diff_state = DiffState::default();
        self.diff_state.wrap_lines = wrap;
    }
}
