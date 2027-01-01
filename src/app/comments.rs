use super::*;

enum SummaryAnnotationTarget {
    Review {
        comment_idx: usize,
    },
    File {
        file_idx: usize,
        comment_idx: usize,
    },
    Line {
        file_idx: usize,
        line: u32,
        side: LineSide,
        comment_idx: usize,
    },
}

impl App {
    /// Whether the `═══ Review Comments ═══` section has anything to show:
    /// a remote review summary, a local review-level comment, or a visible
    /// review-level (line: None) remote thread. Mirrors exactly what the
    /// section renders, so the header gate stays in sync between the renderer
    /// and the annotation model.
    pub fn has_review_section_content(&self) -> bool {
        if !self.forge_review_summaries.is_empty() || !self.session.review_comments.is_empty() {
            return true;
        }
        let visibility = self.session.remote_comments_visibility;
        if matches!(
            visibility,
            crate::forge::remote_comments::PrCommentsVisibility::Hide
        ) {
            return false;
        }
        self.forge_review_threads
            .iter()
            .filter(|thread| thread.line.is_none())
            .any(|thread| visibility.render_decision(thread).is_some())
    }

    /// Whether the `═══ Review Comments ═══` section header should render.
    /// Omitted in single-file view and while the section has no content yet.
    pub fn show_review_comments_header(&self) -> bool {
        !self.is_single_file_view && self.has_review_section_content()
    }

    pub fn comment_navigator_idx_at_screen_row(&self, screen_row: u16) -> Option<usize> {
        let inner = self.comment_navigator_inner_area?;
        if screen_row < inner.y || screen_row >= inner.y + inner.height {
            return None;
        }
        let rel = (screen_row - inner.y) as usize;
        let idx = self.comment_navigator_state.list_state.offset() + rel;
        let total = self.build_comment_navigator_items().len();
        (idx < total).then_some(idx)
    }

    fn comment_navigator_key(annotation: &AnnotatedLine) -> Option<CommentNavigatorKey> {
        match annotation {
            AnnotatedLine::ReviewComment { comment_idx } => Some(CommentNavigatorKey::Review {
                comment_idx: *comment_idx,
            }),
            AnnotatedLine::FileComment {
                file_idx,
                comment_idx,
            } => Some(CommentNavigatorKey::File {
                file_idx: *file_idx,
                comment_idx: *comment_idx,
            }),
            AnnotatedLine::LineComment {
                file_idx,
                line,
                side,
                comment_idx,
            } => Some(CommentNavigatorKey::Line {
                file_idx: *file_idx,
                line: *line,
                side: *side,
                comment_idx: *comment_idx,
            }),
            AnnotatedLine::RemoteThreadLine { thread_idx, .. } => {
                Some(CommentNavigatorKey::Remote {
                    thread_idx: *thread_idx,
                })
            }
            AnnotatedLine::RemoteReviewSummaryLine { summary_idx } => {
                Some(CommentNavigatorKey::RemoteReview {
                    summary_idx: *summary_idx,
                })
            }
            _ => None,
        }
    }

    fn comment_navigator_item_for_key(
        &self,
        key: CommentNavigatorKey,
        target_annotation: usize,
    ) -> Option<CommentNavigatorItem> {
        match key {
            CommentNavigatorKey::Review { comment_idx } => {
                let comment = self.session.review_comments.get(comment_idx)?;
                Some(CommentNavigatorItem {
                    key: CommentNavigatorKey::Review { comment_idx },
                    kind: CommentNavigatorKind::Local(comment.comment_type.clone()),
                    target_annotation,
                    path: None,
                    line: None,
                    side: None,
                    author: Some(comment.author.clone()),
                })
            }
            CommentNavigatorKey::File {
                file_idx,
                comment_idx,
            } => {
                let path = self.diff_files.get(file_idx)?.display_path();
                let review = self.session.files.get(path)?;
                let comment = review.file_comments.get(comment_idx)?;
                Some(CommentNavigatorItem {
                    key: CommentNavigatorKey::File {
                        file_idx,
                        comment_idx,
                    },
                    kind: CommentNavigatorKind::Local(comment.comment_type.clone()),
                    target_annotation,
                    path: Some(path.display().to_string()),
                    line: None,
                    side: None,
                    author: Some(comment.author.clone()),
                })
            }
            CommentNavigatorKey::Line {
                file_idx,
                line,
                side,
                comment_idx,
            } => {
                let path = self.diff_files.get(file_idx)?.display_path();
                let review = self.session.files.get(path)?;
                let comments = review.line_comments.get(&line)?;
                let comment = comments.get(comment_idx)?;
                Some(CommentNavigatorItem {
                    key: CommentNavigatorKey::Line {
                        file_idx,
                        line,
                        side,
                        comment_idx,
                    },
                    kind: CommentNavigatorKind::Local(comment.comment_type.clone()),
                    target_annotation,
                    path: Some(path.display().to_string()),
                    line: Some(line),
                    side: Some(side),
                    author: Some(comment.author.clone()),
                })
            }
            CommentNavigatorKey::Remote { thread_idx } => {
                let thread = self.forge_review_threads.get(thread_idx)?;
                let muted = self
                    .session
                    .remote_comments_visibility
                    .render_decision(thread)?;
                let side = match thread.side {
                    crate::forge::remote_comments::RemoteCommentSide::Right => LineSide::New,
                    crate::forge::remote_comments::RemoteCommentSide::Left => LineSide::Old,
                };
                let author = thread.root().and_then(|c| c.author.clone());
                Some(CommentNavigatorItem {
                    key: CommentNavigatorKey::Remote { thread_idx },
                    kind: CommentNavigatorKind::Remote { muted },
                    target_annotation,
                    path: Some(thread.path.clone()),
                    line: thread.line,
                    side: Some(side),
                    author,
                })
            }
            CommentNavigatorKey::RemoteReview { summary_idx } => {
                let summary = self.forge_review_summaries.get(summary_idx)?;
                Some(CommentNavigatorItem {
                    key: CommentNavigatorKey::RemoteReview { summary_idx },
                    kind: CommentNavigatorKind::Remote { muted: false },
                    target_annotation,
                    path: None,
                    line: None,
                    side: None,
                    author: summary.author.clone(),
                })
            }
        }
    }

    pub fn build_comment_navigator_items(&self) -> Vec<CommentNavigatorItem> {
        let mut items = Vec::new();
        let mut last_key: Option<CommentNavigatorKey> = None;

        for (idx, annotation) in self.line_annotations.iter().enumerate() {
            let Some(key) = Self::comment_navigator_key(annotation) else {
                last_key = None;
                continue;
            };

            if last_key.as_ref() == Some(&key) {
                continue;
            }

            if let Some(item) = self.comment_navigator_item_for_key(key.clone(), idx) {
                items.push(item);
                last_key = Some(key);
            }
        }

        items
    }

    /// Minimum width for each half of the top panel (file list + comment navigator).
    pub const TOP_COMMENT_NAVIGATOR_MIN_WIDTH: u16 = 20;

    /// Whether the comment navigator can be rendered alongside the file list
    /// in a top panel of `top_width` columns.
    pub fn top_comment_navigator_fits(top_width: u16) -> bool {
        top_width >= Self::TOP_COMMENT_NAVIGATOR_MIN_WIDTH * 2
    }

    pub fn has_comment_navigator_items(&self) -> bool {
        !self.build_comment_navigator_items().is_empty()
    }

    /// Whether the comment navigator is currently visible and focusable.
    ///
    /// Uses the layout thresholds so focus stays on visible panes.
    pub fn can_focus_comment_navigator(&self) -> bool {
        if !self.has_comment_navigator_items() {
            return false;
        }
        if self.file_list_position == FileListPosition::Top {
            let available_width = self
                .file_list_area
                .map(|a| a.width + self.comment_navigator_area.map_or(0, |c| c.width))
                .or_else(|| self.diff_area.map(|a| a.width));
            if let Some(width) = available_width {
                return Self::top_comment_navigator_fits(width);
            }
        } else if let Some(area) = self.diff_area {
            return crate::ui::app_layout::side_comment_navigator_fits(area.height);
        }
        true
    }

    pub fn sync_comment_navigator_selection(&mut self, items: &[CommentNavigatorItem]) {
        if items.is_empty() {
            self.comment_navigator_state.list_state.select(None);
            return;
        }

        if self.focused_panel == FocusedPanel::Diff
            && let Some(annotation) = self.line_annotations.get(self.diff_state.cursor_line)
            && let Some(key) = Self::comment_navigator_key(annotation)
            && let Some(idx) = items.iter().position(|item| item.key == key)
        {
            self.comment_navigator_state.select(idx);
            return;
        }

        let selected = self
            .comment_navigator_state
            .selected()
            .min(items.len().saturating_sub(1));
        self.comment_navigator_state.select(selected);
    }

    pub fn comment_navigator_down(&mut self, n: usize) {
        let items = self.build_comment_navigator_items();
        let max_idx = items.len().saturating_sub(1);
        let new_idx = (self.comment_navigator_state.selected() + n).min(max_idx);
        self.comment_navigator_state.select(new_idx);
    }

    pub fn comment_navigator_up(&mut self, n: usize) {
        let new_idx = self.comment_navigator_state.selected().saturating_sub(n);
        self.comment_navigator_state.select(new_idx);
    }

    pub fn comment_navigator_viewport_scroll_down(&mut self, lines: usize) {
        let total = self.build_comment_navigator_items().len();
        let viewport = self.comment_navigator_state.viewport_height.max(1);
        let max_offset = total.saturating_sub(viewport);
        let new_offset = (self.comment_navigator_state.list_state.offset() + lines).min(max_offset);
        *self.comment_navigator_state.list_state.offset_mut() = new_offset;
        if self.comment_navigator_state.selected() < new_offset {
            self.comment_navigator_state.select(new_offset);
        }
    }

    pub fn comment_navigator_viewport_scroll_up(&mut self, lines: usize) {
        let viewport = self.comment_navigator_state.viewport_height.max(1);
        let new_offset = self
            .comment_navigator_state
            .list_state
            .offset()
            .saturating_sub(lines);
        *self.comment_navigator_state.list_state.offset_mut() = new_offset;
        let max_visible = (new_offset + viewport).saturating_sub(1);
        if self.comment_navigator_state.selected() > max_visible {
            self.comment_navigator_state.select(max_visible);
        }
    }

    pub fn jump_to_selected_comment(&mut self) -> bool {
        let items = self.build_comment_navigator_items();
        let Some(item) = items.get(self.comment_navigator_state.selected()) else {
            self.set_message("No comments to navigate");
            return false;
        };
        self.jump_to_comment(item);
        true
    }

    fn jump_to_comment(&mut self, item: &CommentNavigatorItem) {
        let file_idx = item.path.as_deref().and_then(|path| {
            self.diff_files
                .iter()
                .position(|file| file.display_path() == Path::new(path))
        });
        self.move_cursor_to_annotation(item.target_annotation);
        if let Some(file_idx) = file_idx {
            let file_changed = self.diff_state.current_file_idx != file_idx;
            self.diff_state.current_file_idx = file_idx;
            if self.is_single_file_view && file_changed {
                self.rebuild_annotations();
            }
        }
        self.center_cursor();
        self.focused_panel = FocusedPanel::Diff;
    }

    /// Open a comment selected in the summary view in the continuous diff.
    /// Reviewed files and hunks are revealed without changing their persisted
    /// reviewed state.
    pub fn jump_to_summary_comment(&mut self, target: SummaryCommentTarget) -> bool {
        let mut target_file = None;
        let mut target_hunk = None;

        let resolved = match target {
            SummaryCommentTarget::Review { comment_id } => {
                let Some(comment_idx) = self
                    .session
                    .review_comments
                    .iter()
                    .position(|comment| comment.id == comment_id)
                else {
                    self.set_warning("That summary comment no longer exists");
                    return false;
                };
                SummaryAnnotationTarget::Review { comment_idx }
            }
            SummaryCommentTarget::File { path, comment_id } => {
                let Some(file_idx) = self
                    .diff_files
                    .iter()
                    .position(|file| file.display_path() == &path)
                else {
                    self.set_warning("That comment's file is no longer in the diff");
                    return false;
                };
                let Some(comment_idx) = self.session.files.get(&path).and_then(|review| {
                    review
                        .file_comments
                        .iter()
                        .position(|comment| comment.id == comment_id)
                }) else {
                    self.set_warning("That summary comment no longer exists");
                    return false;
                };
                target_file = Some(file_idx);
                SummaryAnnotationTarget::File {
                    file_idx,
                    comment_idx,
                }
            }
            SummaryCommentTarget::Line {
                path,
                line,
                side,
                comment_id,
            } => {
                let Some(file_idx) = self
                    .diff_files
                    .iter()
                    .position(|file| file.display_path() == &path)
                else {
                    self.set_warning("That comment's file is no longer in the diff");
                    return false;
                };
                let Some(comment_idx) = self
                    .session
                    .files
                    .get(&path)
                    .and_then(|review| review.line_comments.get(&line))
                    .and_then(|comments| {
                        comments.iter().position(|comment| comment.id == comment_id)
                    })
                else {
                    self.set_warning("That summary comment no longer exists");
                    return false;
                };

                target_hunk = self.diff_files[file_idx]
                    .hunks
                    .iter()
                    .position(|hunk| {
                        hunk.lines.iter().any(|diff_line| match side {
                            LineSide::Old => diff_line.old_lineno == Some(line),
                            LineSide::New => diff_line.new_lineno == Some(line),
                        })
                    })
                    .map(|hunk_idx| (file_idx, hunk_idx));
                target_file = Some(file_idx);
                SummaryAnnotationTarget::Line {
                    file_idx,
                    line,
                    side,
                    comment_idx,
                }
            }
        };

        let previous_file_idx = self.diff_state.current_file_idx;
        let previous_single_file_view = self.is_single_file_view;
        let previous_revealed_file = self.revealed_reviewed_file.clone();
        let previous_revealed_hunk = self.revealed_reviewed_hunk.clone();

        self.is_single_file_view = false;
        self.revealed_reviewed_file = None;
        self.revealed_reviewed_hunk = None;
        if let Some(file_idx) = target_file {
            self.diff_state.current_file_idx = file_idx;
            // Reveal whatever collapsed the target: a reviewed mark, a
            // generated attribute, or a `Space` override.
            self.reveal_file_if_collapsed(file_idx);
        }
        if let Some((file_idx, hunk_idx)) = target_hunk
            && self.is_hunk_reviewed(file_idx, hunk_idx)
        {
            self.reveal_reviewed_hunk(file_idx, hunk_idx);
        }

        self.rebuild_annotations();
        let annotation_idx =
            self.line_annotations
                .iter()
                .position(|annotation| match (&resolved, annotation) {
                    (
                        SummaryAnnotationTarget::Review { comment_idx },
                        AnnotatedLine::ReviewComment {
                            comment_idx: candidate,
                        },
                    ) => comment_idx == candidate,
                    (
                        SummaryAnnotationTarget::File {
                            file_idx,
                            comment_idx,
                        },
                        AnnotatedLine::FileComment {
                            file_idx: candidate_file,
                            comment_idx: candidate_comment,
                        },
                    ) => file_idx == candidate_file && comment_idx == candidate_comment,
                    (
                        SummaryAnnotationTarget::Line {
                            file_idx,
                            line,
                            side,
                            comment_idx,
                        },
                        AnnotatedLine::LineComment {
                            file_idx: candidate_file,
                            line: candidate_line,
                            side: candidate_side,
                            comment_idx: candidate_comment,
                        },
                    ) => {
                        file_idx == candidate_file
                            && line == candidate_line
                            && side == candidate_side
                            && comment_idx == candidate_comment
                    }
                    _ => false,
                });

        let Some(annotation_idx) = annotation_idx else {
            self.diff_state.current_file_idx = previous_file_idx;
            self.is_single_file_view = previous_single_file_view;
            self.revealed_reviewed_file = previous_revealed_file;
            self.revealed_reviewed_hunk = previous_revealed_hunk;
            self.rebuild_annotations();
            self.set_warning("That comment is hidden by the current diff or filters");
            return false;
        };

        self.move_cursor_to_annotation(annotation_idx);
        self.center_cursor();
        self.focused_panel = FocusedPanel::Diff;
        self.exit_summary_mode();
        true
    }

    pub fn next_comment(&mut self) {
        let items = self.build_comment_navigator_items();
        if items.is_empty() {
            self.set_message("No comments");
            return;
        }

        let cursor = self
            .diff_state
            .cursor_line
            .min(self.line_annotations.len().saturating_sub(1));
        let target_idx = items
            .iter()
            .position(|item| item.target_annotation > cursor)
            .unwrap_or(0);

        self.comment_navigator_state.select(target_idx);
        self.jump_to_comment(&items[target_idx]);
        self.set_message(format!("Comment {}/{}", target_idx + 1, items.len()));
    }

    pub fn prev_comment(&mut self) {
        let items = self.build_comment_navigator_items();
        if items.is_empty() {
            self.set_message("No comments");
            return;
        }

        let cursor = self
            .diff_state
            .cursor_line
            .min(self.line_annotations.len().saturating_sub(1));
        let current_key = self
            .line_annotations
            .get(cursor)
            .and_then(Self::comment_navigator_key);
        let target_idx = items
            .iter()
            .rposition(|item| {
                item.target_annotation < cursor && Some(&item.key) != current_key.as_ref()
            })
            .unwrap_or(items.len() - 1);

        self.comment_navigator_state.select(target_idx);
        self.jump_to_comment(&items[target_idx]);
        self.set_message(format!("Comment {}/{}", target_idx + 1, items.len()));
    }

    /// True when the cursor sits on a local comment whose lifecycle state
    /// has been pushed/submitted to the forge. Such comments are locked from
    /// edit/delete in tuicr to prevent the local state from drifting from
    /// what GitHub now stores.
    pub fn cursor_on_locked_comment(&self) -> bool {
        self.find_comment_location_at_cursor()
            .and_then(|location| self.find_comment(&location))
            .is_some_and(|comment| comment.is_locked())
    }

    /// True when the cursor is on a row that belongs to a review thread fetched
    /// from the forge. Remote threads are read-only; surfaced as a distinct
    /// condition so the handler can produce a clearer message than the generic
    /// "no comment at cursor".
    pub fn cursor_on_remote_thread(&self) -> bool {
        matches!(
            self.line_annotations.get(self.diff_state.cursor_line),
            Some(AnnotatedLine::RemoteThreadLine { .. })
        )
    }

    /// Find the comment at the current cursor position
    pub(crate) fn find_comment_location_at_cursor(&self) -> Option<CommentLocation> {
        let target = self.diff_state.cursor_line;
        let commit_set = self.selected_commit_set();
        match self.line_annotations.get(target) {
            Some(AnnotatedLine::ReviewComment { comment_idx }) => Some(CommentLocation::Review {
                index: *comment_idx,
            }),
            Some(AnnotatedLine::FileComment {
                file_idx,
                comment_idx,
            }) => {
                let path = self.diff_files.get(*file_idx)?.display_path().clone();
                // Guard against stale annotations from an async commit-selection
                // reload: if the comment is no longer visible under the current
                // selection, treat the cursor as not on a comment.
                let visible = self
                    .session
                    .files
                    .get(&path)
                    .and_then(|r| r.file_comments.get(*comment_idx))
                    .is_some_and(|c| Self::comment_visible_with(c, commit_set.as_ref()));
                if !visible {
                    return None;
                }
                Some(CommentLocation::File {
                    path,
                    index: *comment_idx,
                })
            }
            Some(AnnotatedLine::LineComment {
                file_idx,
                line,
                side,
                comment_idx,
            }) => {
                let path = self.diff_files.get(*file_idx)?.display_path().clone();
                let visible = self
                    .session
                    .files
                    .get(&path)
                    .and_then(|r| r.line_comments.get(line))
                    .and_then(|c| c.get(*comment_idx))
                    .is_some_and(|c| Self::comment_visible_with(c, commit_set.as_ref()));
                if !visible {
                    return None;
                }
                Some(CommentLocation::Line {
                    path,
                    line: *line,
                    side: *side,
                    index: *comment_idx,
                })
            }
            _ => None,
        }
    }

    /// Resolve `location` to the comment it points at.
    pub(crate) fn find_comment(&self, location: &CommentLocation) -> Option<&Comment> {
        match location {
            CommentLocation::Review { index } => self.session.review_comments.get(*index),
            CommentLocation::File { path, index } => self
                .session
                .files
                .get(path)
                .and_then(|review| review.file_comments.get(*index)),
            CommentLocation::Line {
                path,
                line,
                side,
                index,
            } => self
                .session
                .files
                .get(path)
                .and_then(|review| review.line_comments.get(line))
                .and_then(|comments| comments.get(*index))
                .filter(|comment| comment.side.unwrap_or(LineSide::New) == *side),
        }
    }

    /// Content of the comment at the current cursor position, if any.
    /// Resolves through the same lookup `dd` and `i` use, so `Y` yanks
    /// exactly the comment the cursor is sitting on.
    pub fn comment_content_at_cursor(&self) -> Option<String> {
        match self.find_comment_location_at_cursor()? {
            CommentLocation::Review { index } => self
                .session
                .review_comments
                .get(index)
                .map(|c| c.content.clone()),
            CommentLocation::File { path, index } => self
                .session
                .files
                .get(&path)
                .and_then(|review| review.file_comments.get(index))
                .map(|c| c.content.clone()),
            CommentLocation::Line {
                path,
                line,
                side,
                index,
            } => self
                .session
                .files
                .get(&path)
                .and_then(|review| review.line_comments.get(&line))
                .and_then(|comments| comments.get(index))
                // Same side guard as the delete path: the annotation index is
                // absolute into the stored Vec, so confirm we landed on the
                // side the cursor is actually showing.
                .filter(|c| c.side.unwrap_or(LineSide::New) == side)
                .map(|c| c.content.clone()),
        }
    }

    /// Content of a remote review comment at the cursor.
    ///
    /// A remote thread is rendered after its anchor line, so accept both its
    /// rendered rows and the diff row it is attached to. Rendered rows retain
    /// their reply identity; an anchor line copies the thread's root comment.
    /// Review-level summaries are already their own annotated rows.
    pub fn remote_comment_content_at_cursor(&self) -> Option<String> {
        use crate::forge::remote_comments::RemoteCommentSide;

        let annotation = self.line_annotations.get(self.diff_state.cursor_line)?;
        let thread_idx = match annotation {
            AnnotatedLine::IssueComment { comment_idx } => {
                return self
                    .pr_info
                    .as_ref()
                    .and_then(|info| info.issue_comments.get(*comment_idx))
                    .map(|comment| comment.body.clone());
            }
            AnnotatedLine::RemoteReviewSummaryLine { summary_idx } => {
                return self
                    .forge_review_summaries
                    .get(*summary_idx)
                    .map(|summary| summary.body.clone());
            }
            AnnotatedLine::RemoteThreadLine {
                thread_idx,
                comment_idx,
            } => {
                return self
                    .forge_review_threads
                    .get(*thread_idx)
                    .and_then(|thread| thread.comments.get(*comment_idx))
                    .map(|comment| comment.body.clone());
            }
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
                let path = self
                    .diff_files
                    .get(*file_idx)?
                    .display_path()
                    .to_string_lossy();
                self.forge_review_threads.iter().position(|thread| {
                    thread.path == path
                        && self
                            .session
                            .remote_comments_visibility
                            .render_decision(thread)
                            .is_some()
                        && match thread.side {
                            RemoteCommentSide::Left => thread.line == *old_lineno,
                            RemoteCommentSide::Right => thread.line == *new_lineno,
                        }
                })
            }
            _ => None,
        }?;

        self.forge_review_threads
            .get(thread_idx)
            .and_then(|thread| thread.root())
            .map(|comment| comment.body.clone())
    }

    /// Delete the comment at the current cursor position, if any
    /// Returns true if a comment was deleted
    pub fn delete_comment_at_cursor(&mut self) -> bool {
        let Some(location) = self.find_comment_location_at_cursor() else {
            return false;
        };
        self.delete_comment(&location)
    }

    /// Delete the selected draft by identity, even when its diff location is gone.
    pub fn delete_selected_summary_comment(&mut self) -> bool {
        let Some(comment_id) = self
            .summary_state
            .comment_ids
            .get(self.summary_state.selected_comment)
        else {
            return false;
        };
        let Some(location) = self.session.find_comment_by_id(comment_id) else {
            return false;
        };
        if !self.delete_comment(&location) {
            return false;
        }
        self.summary_state.selection_needs_scroll = true;
        true
    }

    fn delete_comment(&mut self, location: &CommentLocation) -> bool {
        if !self.session.remove_comment(location) {
            return false;
        }
        let message = match location {
            CommentLocation::Review { .. } => "Review comment deleted".to_string(),
            CommentLocation::File { .. } => "Comment deleted".to_string(),
            CommentLocation::Line { line, .. } => format!("Comment on line {line} deleted"),
        };
        self.dirty = true;
        match self.save_current_session_merging_external() {
            Ok(_) => self.set_message(message),
            Err(e) => self.set_error(format!("{message}; autosave failed: {e}")),
        }
        self.rebuild_annotations();
        true
    }

    pub fn clear_comments(&mut self, scope: ClearScope) {
        let description_was_reviewed = self.session.pr_description_reviewed;
        let (cleared, unreviewed) = self.session.clear_comments(scope);
        let description_unreviewed =
            description_was_reviewed && !self.session.pr_description_reviewed;
        // `:clear` starts the review over, so `Space` overrides and reveals go
        // too, letting every file fall back to its reviewed/generated default.
        let had_overrides = scope == ClearScope::CommentsAndReviewed
            && (!self.collapse_override.is_empty() || self.revealed_reviewed_file.is_some());
        if scope == ClearScope::CommentsAndReviewed {
            self.collapse_override.clear();
            self.revealed_reviewed_file = None;
        }
        if had_overrides && cleared == 0 && unreviewed == 0 && !description_unreviewed {
            self.rebuild_annotations();
        }
        if cleared == 0 && unreviewed == 0 && !description_unreviewed {
            self.set_message("No comments to clear");
            return;
        }

        self.dirty = true;
        self.rebuild_annotations();
        let msg = match (cleared, unreviewed) {
            (0, 0) => "Unreviewed the PR description".to_string(),
            (0, n) => format!("Unreviewed {n} files"),
            (c, 0) => format!("Cleared {c} comments"),
            (c, n) => format!("Cleared {c} comments, unreviewed {n} files"),
        };
        self.set_message(msg);
    }

    /// True if two annotation rows belong to the same rendered comment.
    /// `AnnotatedLine` is not `Eq`, so compare the identifying fields.
    fn same_comment(a: &AnnotatedLine, b: &AnnotatedLine) -> bool {
        use AnnotatedLine::{FileComment, LineComment, ReviewComment};
        match (a, b) {
            (ReviewComment { comment_idx: x }, ReviewComment { comment_idx: y }) => x == y,
            (
                FileComment {
                    file_idx: f1,
                    comment_idx: c1,
                },
                FileComment {
                    file_idx: f2,
                    comment_idx: c2,
                },
            ) => f1 == f2 && c1 == c2,
            (
                LineComment {
                    file_idx: f1,
                    line: l1,
                    side: s1,
                    comment_idx: c1,
                },
                LineComment {
                    file_idx: f2,
                    line: l2,
                    side: s2,
                    comment_idx: c2,
                },
            ) => f1 == f2 && l1 == l2 && s1 == s2 && c1 == c2,
            _ => false,
        }
    }

    /// First annotation row of the comment rendered at `cursor_line` (or
    /// `cursor_line` itself when it isn't on a comment).
    pub(in crate::app) fn comment_block_start(&self, cursor_line: usize) -> usize {
        let Some(cur) = self.line_annotations.get(cursor_line) else {
            return cursor_line;
        };
        let mut start = cursor_line;
        while start > 0
            && self
                .line_annotations
                .get(start - 1)
                .is_some_and(|prev| Self::same_comment(prev, cur))
        {
            start -= 1;
        }
        start
    }

    /// Byte offset in the loaded `comment_buffer` for the start
    /// (`cursor_at_end == false`) or end of the comment line the diff cursor is
    /// on. The comment's block begins at annotation row `block_start` (row 0 =
    /// top border, then one row per wrapped segment, then the bottom border).
    pub(in crate::app) fn comment_current_line_cursor(
        &self,
        block_start: usize,
        cursor_at_end: bool,
    ) -> usize {
        let content = &self.comment_buffer;
        let content_area = self.diff_state.viewport_width.saturating_sub(10);
        // Visual content row under the cursor (skip the top border at row 0).
        let visual_target = self
            .diff_state
            .cursor_line
            .saturating_sub(block_start)
            .saturating_sub(1);

        let mut visual = 0usize;
        let mut byte = 0usize;
        let mut line_start = 0usize;
        let mut line_len = 0usize;
        for line in content.split('\n') {
            line_start = byte;
            line_len = line.len();
            let segs = crate::ui::comment_panel::wrap_segments(line, content_area)
                .len()
                .max(1);
            if visual_target < visual + segs {
                return if cursor_at_end {
                    line_start + line_len
                } else {
                    line_start
                };
            }
            visual += segs;
            byte += line.len() + 1;
        }
        // Cursor on the bottom border or past the content: use the last line.
        if cursor_at_end {
            line_start + line_len
        } else {
            line_start
        }
    }

    /// Enter edit mode for the comment at the current cursor position.
    /// `cursor_at_end` places the text cursor at the end of the current comment
    /// line (vim `A` / the default non-vim behavior); otherwise at its start
    /// (vim `i`). Returns true if a comment was found and edit mode entered.
    pub fn enter_edit_mode(&mut self, cursor_at_end: bool) -> bool {
        if self.cursor_on_locked_comment() {
            return false;
        }
        let location = self.find_comment_location_at_cursor();
        // First annotation row of the comment under the cursor, so we can place
        // the text cursor on the line the diff cursor is actually pointing at.
        let block_start = self.comment_block_start(self.diff_state.cursor_line);
        let is_review_level = matches!(location, Some(CommentLocation::Review { .. }));
        let is_file_level = matches!(location, Some(CommentLocation::File { .. }));

        // Every index is the absolute one into the stored comments.
        let found = match location {
            Some(CommentLocation::Review { index }) => {
                let comment = self.session.review_comments.get(index);
                comment.map(|comment| (comment, None))
            }
            Some(CommentLocation::File { path, index }) => {
                let review = self.session.files.get(&path);
                review
                    .and_then(|review| review.file_comments.get(index))
                    .map(|comment| (comment, None))
            }
            Some(CommentLocation::Line {
                path,
                line,
                side,
                index,
            }) => {
                let review = self.session.files.get(&path);
                review
                    .and_then(|review| review.line_comments.get(&line)?.get(index))
                    .filter(|comment| comment.side.unwrap_or(LineSide::New) == side)
                    .map(|comment| (comment, Some((line, side))))
            }
            None => None,
        };
        let Some((comment, line)) = found else {
            return false;
        };

        self.input_mode = InputMode::Comment;
        self.diff_state.scroll_x = 0;
        self.comment_buffer = comment.content.clone();
        self.comment_type = comment.comment_type.clone();
        self.editing_comment_id = Some(comment.id.clone());
        self.comment_cursor = self.comment_current_line_cursor(block_start, cursor_at_end);
        self.comment_is_review_level = is_review_level;
        self.comment_is_file_level = is_file_level;
        self.comment_line = line;
        true
    }

    /// Opens the comment box on one line.
    pub(crate) fn enter_line_comment_mode(&mut self, line: u32, side: LineSide) {
        self.reveal_collapsed_file_under_cursor();
        self.begin_comment_mode();
        self.comment_line = Some((line, side));
    }

    /// Opens the comment box on the whole file.
    pub(crate) fn enter_file_comment_mode(&mut self) {
        self.reveal_collapsed_file_under_cursor();
        self.begin_comment_mode();
        self.comment_is_file_level = true;
    }

    /// Opens the comment box on a range. A range comment is stored under its end
    /// line, so the anchor line and the range are set together.
    pub(crate) fn enter_range_comment_mode(&mut self, range: LineRange, side: LineSide) {
        self.reveal_collapsed_file_under_cursor();
        self.begin_comment_mode();
        self.comment_line = Some((range.end, side));
        self.comment_line_range = Some((range, side));
    }

    /// Opens the comment box on the whole review. The comment box renders in the
    /// `Review Comments` section above the files, so opening it never expands a
    /// collapsed file.
    pub fn enter_review_comment_mode(&mut self) {
        self.begin_comment_mode();
        self.comment_is_review_level = true;
    }

    /// Opens a reply to the comment at `location`, inheriting the parent's anchor
    /// (line, range, file or review) and `commit_id`. The reply is a local draft
    /// on any parent, including pushed or submitted ones.
    pub(crate) fn enter_reply_mode(&mut self, location: &CommentLocation) {
        let Some(parent) = self.find_comment(location) else {
            self.set_warning("Reply target comment is no longer available");
            return;
        };
        let parent_range = parent.line_range;
        let parent_commit_id = parent.commit_id.clone();
        match location {
            CommentLocation::Line { line, side, .. } => match parent_range {
                Some(range) => self.enter_range_comment_mode(range, *side),
                None => self.enter_line_comment_mode(*line, *side),
            },
            CommentLocation::File { .. } => self.enter_file_comment_mode(),
            CommentLocation::Review { .. } => self.enter_review_comment_mode(),
        }
        self.reply_commit_id = Some(parent_commit_id);
    }

    pub fn exit_comment_mode(&mut self) {
        self.input_mode = InputMode::Normal;
        self.comment_buffer.clear();
        self.comment_cursor = 0;
        self.comment_preferred_column = None;
        self.comment_vim_editor = None;
        self.comment_vim_command = None;
        self.comment_vim_pending = CommentVimPending::None;
        self.comment_is_review_level = false;
        self.editing_comment_id = None;
        self.comment_line_range = None;
        self.reply_commit_id = None;
    }

    /// Opens a line comment on `line`, or a file comment when `line` is `None`.
    pub fn enter_comment_mode(&mut self, file_level: bool, line: Option<(u32, LineSide)>) {
        match line {
            Some((line, side)) => {
                self.enter_line_comment_mode(line, side);
                if file_level {
                    self.set_warning(
                        "enter_comment_mode: conflicting args file_level=true and line=Some(..)",
                    );
                }
            }
            None => {
                // A comment without a line anchor is file-level.
                self.enter_file_comment_mode();
                if !file_level {
                    self.set_warning(
                        "enter_comment_mode: conflicting args file_level=false and line=None",
                    );
                }
            }
        }
    }

    /// Resets the comment box to a new empty comment. Every entry point that
    /// opens the comment box calls this, then writes only its own anchor.
    fn begin_comment_mode(&mut self) {
        self.input_mode = InputMode::Comment;
        if self.diff_view_mode != DiffViewMode::SideBySide {
            self.diff_state.scroll_x = 0;
        }
        self.comment_buffer.clear();
        self.comment_cursor = 0;
        self.comment_type = self.default_comment_type();
        self.comment_is_review_level = false;
        self.comment_is_file_level = false;
        self.comment_line = None;
        self.comment_line_range = None;
        self.editing_comment_id = None;
        self.reply_commit_id = None;
    }

    /// A file-scoped comment box and its saved comment render in the file body,
    /// so starting a comment on a collapsed file's row expands that file.
    fn reveal_collapsed_file_under_cursor(&mut self) {
        if let Some(file_idx) = self
            .line_annotations
            .get(self.diff_state.cursor_line)
            .and_then(annotation_file_idx)
            && self.reveal_file_if_collapsed(file_idx)
        {
            self.rebuild_annotations();
        }
    }

    /// True when the comment with this id has already been written to the forge.
    fn comment_is_locked(&self, id: &str) -> bool {
        self.session
            .review_comments
            .iter()
            .chain(self.session.files.values().flat_map(|f| {
                f.file_comments
                    .iter()
                    .chain(f.line_comments.values().flatten())
            }))
            .any(|c| c.id == id && c.is_locked())
    }

    pub fn save_comment(&mut self) {
        if self.comment_buffer.trim().is_empty() {
            self.set_message("Comment cannot be empty");
            return;
        }

        let content = self.comment_buffer.trim().to_string();

        let mut message = "Error: Could not save comment".to_string();
        let mut autosave_error = None;
        let mut anchor_conflict: Option<&'static str> = None;

        // Check if we're editing an existing comment
        if let Some(editing_id) = self.editing_comment_id.clone() {
            if self.comment_is_locked(&editing_id) {
                // Keep the mode and buffer so the typed text is not lost.
                self.set_warning("Comment was submitted and is now read-only");
                return;
            }
            let comment_type = self.comment_type.clone();
            // The comment is found by its own location, not the cursor's file.
            let session = &mut self.session;
            if let Some(comment) = session
                .review_comments
                .iter_mut()
                .find(|c| c.id == editing_id)
            {
                comment.content = content.clone();
                comment.comment_type = comment_type;
                message = "Review comment updated".to_string();
            } else if let Some(comment) = session
                .files
                .values_mut()
                .flat_map(|r| r.file_comments.iter_mut())
                .find(|c| c.id == editing_id)
            {
                comment.content = content.clone();
                comment.comment_type = comment_type;
                message = "Comment updated".to_string();
            } else if let Some((line, comment)) = session
                .files
                .values_mut()
                .flat_map(|r| r.line_comments.iter_mut())
                .find_map(|(line, comments)| {
                    comments
                        .iter_mut()
                        .find(|c| c.id == editing_id)
                        .map(|c| (*line, c))
                })
            {
                comment.content = content.clone();
                comment.comment_type = comment_type;
                message = format!("Comment on line {line} updated");
            } else {
                message = "Error: Comment to edit not found".to_string();
            }
        } else if self.comment_is_review_level {
            let request = AddCommentRequest {
                target: CommentTarget::Review,
                content,
                comment_type: self.comment_type.clone(),
                author: self.username.clone(),
                commit_id: None,
            };
            message = match add_comment_to_session(&mut self.session, request) {
                Ok(_) => "Review comment added".to_string(),
                Err(e) => format!("Error: Could not save comment: {e}"),
            };
        } else if let Some(path) = self.current_file_path().cloned() {
            // A reply keeps its parent's `commit_id` so it stays visible
            // exactly where the parent is, even after the selection widens.
            let commit_id = match self.reply_commit_id.clone() {
                Some(inherited) => inherited,
                None => self.commit_id_for_new_comment_on(&path),
            };
            let (target, success_message) = if self.comment_is_file_level {
                anchor_conflict = if self.comment_line.is_some() {
                    Some(
                        "save_comment: conflicting args comment_is_file_level=true and comment_line=Some(..)",
                    )
                } else if self.comment_line_range.is_some() {
                    Some(
                        "save_comment: conflicting args comment_is_file_level=true and comment_line_range=Some(..)",
                    )
                } else {
                    None
                };
                (
                    CommentTarget::File { path },
                    "File comment added".to_string(),
                )
            } else if let Some((range, side)) = self.comment_line_range {
                let message = if range.is_single() {
                    format!("Comment added to line {}", range.end)
                } else {
                    format!("Comment added to lines {}-{}", range.start, range.end)
                };
                (CommentTarget::LineRange { path, range, side }, message)
            } else if let Some((line, side)) = self.comment_line {
                (
                    CommentTarget::Line { path, line, side },
                    format!("Comment added to line {line}"),
                )
            } else {
                // A comment without a line anchor is file-level.
                anchor_conflict = Some(
                    "save_comment: conflicting args comment_is_file_level=false and comment_line=None",
                );
                (
                    CommentTarget::File { path },
                    "File comment added".to_string(),
                )
            };

            let request = AddCommentRequest {
                target,
                content,
                comment_type: self.comment_type.clone(),
                author: self.username.clone(),
                commit_id,
            };
            message = match add_comment_to_session(&mut self.session, request) {
                Ok(_) => success_message,
                Err(e) => format!("Error: Could not save comment: {e}"),
            };
        }

        if !message.starts_with("Error:") {
            self.dirty = true;
            if let Err(e) = self.save_current_session_merging_external() {
                autosave_error = Some(format!("{message}; autosave failed: {e}"));
            }
        }
        if let Some(error) = autosave_error {
            self.set_error(error);
        } else if let Some(warning) = anchor_conflict {
            self.set_warning(warning);
        } else {
            self.set_message(message);
        }
        self.rebuild_annotations();

        self.exit_comment_mode();
    }

    pub fn cycle_comment_type(&mut self) {
        if self.comment_types.is_empty() {
            return;
        }
        if self.comment_types.len() == 1 {
            self.set_message("Only one comment type configured");
            return;
        }

        let current_id = self.comment_type.id().to_string();
        let current_index = self
            .comment_types
            .iter()
            .position(|comment_type| comment_type.id == current_id)
            .unwrap_or(0);
        let next_index = (current_index + 1) % self.comment_types.len();
        let next_id = self.comment_types[next_index].id.clone();
        self.comment_type = CommentType::from_id(&next_id);
        self.announce_comment_type();
    }

    pub fn cycle_comment_type_reverse(&mut self) {
        if self.comment_types.is_empty() {
            return;
        }
        if self.comment_types.len() == 1 {
            self.set_message("Only one comment type configured");
            return;
        }

        let current_id = self.comment_type.id();
        let current_index = self
            .comment_types
            .iter()
            .position(|comment_type| comment_type.id == current_id)
            .unwrap_or(0);
        let prev_index = if current_index == 0 {
            self.comment_types.len() - 1
        } else {
            current_index - 1
        };
        self.comment_type = CommentType::from_id(&self.comment_types[prev_index].id);
        self.announce_comment_type();
    }

    /// Emit a status message naming the current comment type. `None` has an
    /// empty label, so fall back to its id (`none`) for legible feedback.
    fn announce_comment_type(&mut self) {
        let comment_type = self.comment_type.clone();
        let label = self.comment_type_label(&comment_type);
        let display = if label.is_empty() {
            comment_type.id().to_string()
        } else {
            label
        };
        self.set_message(format!("Comment type: {display}"));
    }
}
