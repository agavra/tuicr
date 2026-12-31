use super::*;
use crate::input::KeyContext;

impl App {
    pub fn set_message(&mut self, msg: impl Into<String>) {
        self.set_message_inner(msg, MessageType::Info, Some(MESSAGE_TTL_INFO));
    }

    pub fn set_warning(&mut self, msg: impl Into<String>) {
        self.set_message_inner(msg, MessageType::Warning, Some(MESSAGE_TTL_WARNING));
    }

    /// Show `success` after a copy, or a warning when `clipboard_command`
    /// failed and another method copied the text instead.
    pub(crate) fn set_copy_status(
        &mut self,
        copy: &crate::output::markdown::ClipboardCopy,
        success: impl Into<String>,
    ) {
        match &copy.fallback_warning {
            Some(warning) => self.set_warning(warning.clone()),
            None => self.set_message(success),
        }
    }

    pub fn set_error(&mut self, msg: impl Into<String>) {
        self.set_message_inner(msg, MessageType::Error, None);
    }

    /// Warning that stays until something else overwrites it. Used for state-tied
    /// messages like the dirty-quit prompt where the visual must outlive any TTL.
    pub fn set_sticky_warning(&mut self, msg: impl Into<String>) {
        self.set_message_inner(msg, MessageType::Warning, None);
    }

    fn set_message_inner(
        &mut self,
        msg: impl Into<String>,
        message_type: MessageType,
        ttl: Option<Duration>,
    ) {
        if self.input_mode == InputMode::MessageDetails {
            if message_type == MessageType::Error {
                self.help_state.scroll_offset = 0;
            } else {
                self.input_mode = self.overlay_return_mode;
            }
        }
        self.message = Some(Message {
            content: msg.into(),
            message_type,
            expires_at: ttl.map(|d| Instant::now() + d),
        });
    }

    /// Returns `true` if a message was cleared so the main loop can
    /// schedule a redraw.
    pub fn clear_expired_message(&mut self) -> bool {
        let expired = self
            .message
            .as_ref()
            .and_then(|m| m.expires_at)
            .is_some_and(|t| Instant::now() >= t);
        if expired {
            self.message = None;
        }
        expired
    }

    /// Ask for the next frame to repaint every cell. ratatui only writes the
    /// cells that differ from its last frame, so this is what fixes a screen
    /// the terminal has garbled behind tuicr's back.
    pub fn request_full_redraw(&mut self) {
        self.full_redraw_pending = true;
    }

    /// Returns `true`, once, if a full redraw was requested since the last
    /// call. The main loop calls this before each draw.
    pub fn take_full_redraw(&mut self) -> bool {
        std::mem::take(&mut self.full_redraw_pending)
    }

    pub fn enter_command_mode(&mut self) {
        self.command_return_mode = self.input_mode;
        self.input_mode = InputMode::Command;
        self.command_buffer.clear();
        self.command_completion = None;
    }

    pub fn exit_command_mode(&mut self) {
        self.input_mode = self.command_return_mode;
        self.command_buffer.clear();
        self.command_completion = None;
    }

    pub fn enter_search_mode(&mut self) {
        self.search_return_mode = self.input_mode;
        self.input_mode = InputMode::Search;
        self.search_buffer.clear();
    }

    pub fn exit_search_mode(&mut self) {
        self.input_mode = self.search_return_mode;
        self.search_buffer.clear();
    }

    pub fn searching_help(&self) -> bool {
        self.input_mode == InputMode::Search && self.search_return_mode == InputMode::Help
    }

    pub fn open_message_details(&mut self) {
        if self
            .message
            .as_ref()
            .is_some_and(|message| message.message_type == MessageType::Error)
        {
            self.overlay_return_mode = self.input_mode;
            self.input_mode = InputMode::MessageDetails;
            self.help_state.scroll_offset = 0;
        } else {
            self.set_message("No current error");
        }
    }

    pub fn toggle_help(&mut self) {
        match self.input_mode {
            InputMode::Help | InputMode::MessageDetails => {
                self.input_mode = self.overlay_return_mode;
            }
            _ => {
                self.overlay_return_mode = self.input_mode;
                self.input_mode = InputMode::Help;
                self.help_state.scroll_offset = 0;
                self.help_state.horizontal_offset = 0;
            }
        }
    }

    pub fn help_scroll_down(&mut self, lines: usize) {
        let max_offset = self
            .help_state
            .total_lines
            .saturating_sub(self.help_state.viewport_height);
        self.help_state.scroll_offset = (self.help_state.scroll_offset + lines).min(max_offset);
    }

    pub fn help_scroll_up(&mut self, lines: usize) {
        self.help_state.scroll_offset = self.help_state.scroll_offset.saturating_sub(lines);
    }

    pub fn help_scroll_right(&mut self, columns: usize) {
        self.help_state.scroll_right(columns);
    }

    pub fn help_scroll_left(&mut self, columns: usize) {
        self.help_state.scroll_left(columns);
    }

    pub fn help_scroll_to_top(&mut self) {
        self.help_state.scroll_offset = 0;
    }

    pub fn help_scroll_to_bottom(&mut self) {
        let max_offset = self
            .help_state
            .total_lines
            .saturating_sub(self.help_state.viewport_height);
        self.help_state.scroll_offset = max_offset;
    }

    /// The keymap context for the current state, or `None` while a text
    /// input (the `:` line, a search, a filter, the comment box) owns the
    /// keyboard.
    pub fn key_context(&self) -> Option<KeyContext> {
        Some(match self.input_mode {
            InputMode::Command | InputMode::Search | InputMode::Comment => return None,
            InputMode::Normal if self.file_tree_prompt_editing() => return None,
            InputMode::CommitSelect if self.pr_filter_editing() => return None,
            InputMode::ThemePicker if self.theme_picker_filtering() => return None,
            InputMode::FilePicker if self.file_picker_filtering() => return None,
            InputMode::ApplyReview if self.apply_review_filtering() => return None,
            InputMode::Normal => match self.focused_panel {
                FocusedPanel::Diff => KeyContext::Diff,
                FocusedPanel::FileList => KeyContext::FileTree,
                FocusedPanel::Comments => KeyContext::Comments,
                FocusedPanel::CommitSelector => KeyContext::Commits,
            },
            InputMode::VisualSelect => KeyContext::Visual,
            InputMode::Summary => KeyContext::Summary,
            InputMode::Help => KeyContext::Help,
            InputMode::MessageDetails => KeyContext::Messages,
            InputMode::Confirm => KeyContext::Confirm,
            InputMode::SubmitResolver => KeyContext::SubmitResolver,
            InputMode::SubmitConfirm => KeyContext::SubmitConfirm,
            InputMode::SubmitActionPicker => KeyContext::SubmitPicker,
            InputMode::CommitSelect => KeyContext::Targets,
            InputMode::ThemePicker => KeyContext::ThemePicker,
            InputMode::FilePicker => KeyContext::FilePicker,
            InputMode::ApplyReview => KeyContext::ApplyReview,
        })
    }

    pub fn enter_summary_mode(&mut self) {
        self.input_mode = InputMode::Summary;
        self.summary_state.selected_comment = 0;
        self.summary_state.scroll_offset = 0;
        self.summary_state.comment_ranges.clear();
        self.summary_state.targets.clear();
        self.summary_state.comment_ids.clear();
        self.summary_state.selection_needs_scroll = true;
    }

    pub fn exit_summary_mode(&mut self) {
        self.input_mode = InputMode::Normal;
        self.summary_state.comment_ranges.clear();
        self.summary_state.targets.clear();
        self.summary_state.comment_ids.clear();
        self.summary_state.selection_needs_scroll = false;
    }

    pub(crate) fn update_summary_layout(
        &mut self,
        comment_ranges: Vec<(usize, usize)>,
        targets: Vec<Option<SummaryCommentTarget>>,
        comment_ids: Vec<String>,
        total_lines: usize,
        viewport_height: usize,
    ) {
        debug_assert_eq!(comment_ranges.len(), targets.len());
        debug_assert_eq!(comment_ranges.len(), comment_ids.len());
        let layout_changed = self.summary_state.comment_ranges != comment_ranges
            || self.summary_state.viewport_height != viewport_height;
        self.summary_state.comment_ranges = comment_ranges;
        self.summary_state.targets = targets;
        self.summary_state.comment_ids = comment_ids;
        self.summary_state.total_lines = total_lines;
        self.summary_state.viewport_height = viewport_height;

        let comment_count = self.summary_state.comment_ranges.len();
        if comment_count == 0 {
            self.summary_state.selected_comment = 0;
            self.summary_state.scroll_offset = 0;
            self.summary_state.selection_needs_scroll = false;
            return;
        }

        let clamped_selection = self
            .summary_state
            .selected_comment
            .min(comment_count.saturating_sub(1));
        if clamped_selection != self.summary_state.selected_comment || layout_changed {
            self.summary_state.selection_needs_scroll = true;
        }
        self.summary_state.selected_comment = clamped_selection;

        if self.summary_state.selection_needs_scroll {
            self.ensure_summary_selection_visible();
        } else {
            let max_offset = total_lines.saturating_sub(viewport_height);
            self.summary_state.scroll_offset = self.summary_state.scroll_offset.min(max_offset);
        }
    }

    pub fn summary_select_down(&mut self, comments: usize) {
        let max_selection = self.summary_state.comment_ranges.len().saturating_sub(1);
        self.summary_state.selected_comment = self
            .summary_state
            .selected_comment
            .saturating_add(comments)
            .min(max_selection);
        self.summary_state.selection_needs_scroll = true;
        self.ensure_summary_selection_visible();
    }

    pub fn summary_select_up(&mut self, comments: usize) {
        self.summary_state.selected_comment =
            self.summary_state.selected_comment.saturating_sub(comments);
        self.summary_state.selection_needs_scroll = true;
        self.ensure_summary_selection_visible();
    }

    fn ensure_summary_selection_visible(&mut self) {
        let Some(&(start, end)) = self
            .summary_state
            .comment_ranges
            .get(self.summary_state.selected_comment)
        else {
            return;
        };
        let viewport_height = self.summary_state.viewport_height;
        if viewport_height == 0 {
            return;
        }

        let selected_height = end.saturating_sub(start);
        let viewport_end = self
            .summary_state
            .scroll_offset
            .saturating_add(viewport_height);
        if selected_height >= viewport_height || start < self.summary_state.scroll_offset {
            self.summary_state.scroll_offset = start;
        } else if end > viewport_end {
            self.summary_state.scroll_offset = end.saturating_sub(viewport_height);
        }

        let max_offset = self
            .summary_state
            .total_lines
            .saturating_sub(viewport_height);
        self.summary_state.scroll_offset = self.summary_state.scroll_offset.min(max_offset);
        self.summary_state.selection_needs_scroll = false;
    }

    pub fn summary_scroll_down(&mut self, lines: usize) {
        let max_offset = self
            .summary_state
            .total_lines
            .saturating_sub(self.summary_state.viewport_height);
        self.summary_state.scroll_offset =
            (self.summary_state.scroll_offset + lines).min(max_offset);
        self.sync_summary_selection_to_viewport(true);
    }

    pub fn summary_scroll_up(&mut self, lines: usize) {
        self.summary_state.scroll_offset = self.summary_state.scroll_offset.saturating_sub(lines);
        self.sync_summary_selection_to_viewport(false);
    }

    pub fn summary_select_first(&mut self) {
        self.summary_state.selected_comment = 0;
        self.summary_state.selection_needs_scroll = true;
        self.ensure_summary_selection_visible();
    }

    pub fn summary_select_last(&mut self) {
        self.summary_state.selected_comment =
            self.summary_state.comment_ranges.len().saturating_sub(1);
        self.summary_state.selection_needs_scroll = true;
        self.ensure_summary_selection_visible();
    }

    fn sync_summary_selection_to_viewport(&mut self, scrolling_down: bool) {
        let viewport_start = self.summary_state.scroll_offset;
        let viewport_end = viewport_start.saturating_add(self.summary_state.viewport_height);
        let is_visible =
            |(start, end): &(usize, usize)| *end > viewport_start && *start < viewport_end;
        let current_selection = self.summary_state.selected_comment;
        let current_is_visible = self
            .summary_state
            .comment_ranges
            .get(current_selection)
            .is_some_and(is_visible);
        let visible_selection = if current_is_visible {
            Some(current_selection)
        } else if scrolling_down {
            self.summary_state
                .comment_ranges
                .iter()
                .enumerate()
                .skip(current_selection.saturating_add(1))
                .find(|(_, range)| is_visible(range))
                .map(|(idx, _)| idx)
        } else {
            self.summary_state
                .comment_ranges
                .iter()
                .enumerate()
                .take(current_selection)
                .rev()
                .find(|(_, range)| is_visible(range))
                .map(|(idx, _)| idx)
        }
        .or_else(|| {
            self.summary_state
                .comment_ranges
                .iter()
                .position(is_visible)
        });

        if let Some(selected_comment) = visible_selection {
            self.summary_state.selected_comment = selected_comment;
        } else if let Some((selected_comment, &(start, _))) = self
            .summary_state
            .comment_ranges
            .iter()
            .enumerate()
            .find(|(_, (start, _))| *start >= viewport_start)
        {
            self.summary_state.selected_comment = selected_comment;
            self.summary_state.scroll_offset = start;
        } else if let Some((selected_comment, &(_, end))) = self
            .summary_state
            .comment_ranges
            .iter()
            .enumerate()
            .next_back()
        {
            self.summary_state.selected_comment = selected_comment;
            self.summary_state.scroll_offset =
                end.saturating_sub(self.summary_state.viewport_height);
        }
        self.summary_state.selection_needs_scroll = false;
    }

    pub fn enter_confirm_mode(&mut self, action: ConfirmAction) {
        self.input_mode = InputMode::Confirm;
        self.pending_confirm = Some(action);
    }

    pub fn exit_confirm_mode(&mut self) {
        // Not every prompt is a quit prompt: a Sessions-tab delete has to drop
        // the user back on the selector, not into an empty diff behind it.
        self.input_mode = self
            .pending_confirm
            .map_or(InputMode::Normal, ConfirmAction::return_mode);
        self.pending_confirm = None;
        self.pending_draft_delete = None;
        self.pending_draft_state = None;
    }
}
