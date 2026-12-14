//! Links and images in the PR description and comments: `<leader>x` opens the
//! one on the cursor's line, `:links` lists them all. Several open the link
//! chooser (`InputMode::LinkPicker`).

use super::*;
use crate::syntax::{BodyLink, body_links};
use crate::ui::comment_panel::{body_line_at_row, comment_box_line_at};
use crate::ui::pr_info_panel::pr_info_content_width;

impl App {
    /// Links on the cursor's line of the PR description or of a comment. On a
    /// row of that text which shows none of its lines (a comment's border, the
    /// description's title or status rows), every link in it.
    pub(crate) fn links_at_cursor(&self) -> Vec<BodyLink> {
        let cursor = self.diff_state.cursor_line;
        let width = self.diff_state.viewport_width;
        let Some(annotation) = self.line_annotations.get(cursor) else {
            return Vec::new();
        };
        // Row within the comment box; 0 is its top border.
        let box_row = cursor - self.comment_block_start(cursor);
        let (body, line) = match annotation {
            AnnotatedLine::PrInfoLine { line_idx } => {
                let Some(info) = &self.pr_info else {
                    return Vec::new();
                };
                let body = info.details.body.clone();
                // Row 0 is the title; a reviewed description is only that row.
                let line = line_idx
                    .checked_sub(1)
                    .filter(|_| !self.session.pr_description_reviewed)
                    .and_then(|row| body_line_at_row(&body, pr_info_content_width(width), row));
                (body, line)
            }
            AnnotatedLine::IssueComment { .. } => {
                let Some(body) = self.remote_comment_content_at_cursor() else {
                    return Vec::new();
                };
                let line = comment_box_line_at(&body, width, box_row);
                (body, line)
            }
            // Remote boxes show one row per line, under one header row.
            AnnotatedLine::RemoteReviewSummaryLine { .. }
            | AnnotatedLine::RemoteThreadLine { .. } => {
                let Some(body) = self.remote_comment_content_at_cursor() else {
                    return Vec::new();
                };
                let lines = body.split('\n').count();
                let line = box_row.checked_sub(1).filter(|line| *line < lines);
                (body, line)
            }
            _ => {
                let Some(body) = self.comment_content_at_cursor() else {
                    return Vec::new();
                };
                let line = comment_box_line_at(&body, width, box_row);
                (body, line)
            }
        };
        let links = body_links(&body);
        match line {
            Some(line) => links.into_iter().filter(|link| link.line == line).collect(),
            None => links,
        }
    }

    /// Every link in the PR description, its conversation comments, review
    /// summaries and the review threads on screen.
    pub(crate) fn pr_links(&self) -> Vec<BodyLink> {
        let mut bodies: Vec<&str> = Vec::new();
        if let Some(info) = &self.pr_info {
            bodies.push(&info.details.body);
            bodies.extend(info.issue_comments.iter().map(|c| c.body.as_str()));
        }
        bodies.extend(self.forge_review_summaries.iter().map(|s| s.body.as_str()));
        let visibility = &self.session.remote_comments_visibility;
        for thread in &self.forge_review_threads {
            if visibility.render_decision(thread).is_some() {
                bodies.extend(thread.comments.iter().map(|c| c.body.as_str()));
            }
        }
        bodies.into_iter().flat_map(body_links).collect()
    }

    /// `<leader>x`: open the link on the cursor's line.
    pub fn open_link_at_cursor(&mut self) {
        let links = self.links_at_cursor();
        self.open_links(links, "No link on this line");
    }

    /// `:links`: choose among every link of the pull request.
    pub fn list_links(&mut self) {
        let links = self.pr_links();
        self.open_links(links, "No links in the PR description or comments");
    }

    /// Open the only link, or let the user choose among several.
    fn open_links(&mut self, links: Vec<BodyLink>, none: &str) {
        match links.as_slice() {
            [] => self.set_message(none),
            [link] => {
                let url = link.url.clone();
                self.open_url(&url);
            }
            _ => {
                self.link_picker = LinkPickerState { links, selected: 0 };
                self.input_mode = InputMode::LinkPicker;
            }
        }
    }

    /// Open `url` in the default browser and say so.
    pub(crate) fn open_url(&mut self, url: &str) {
        match crate::process::open_url(url) {
            Ok(()) => self.set_message(format!("Opened {url}")),
            Err(e) => self.set_warning(format!("Failed to open {url}: {e}")),
        }
    }

    /// Move the chooser's highlight, clamped to the list.
    pub fn move_link_picker_selection(&mut self, delta: isize) {
        let last = self.link_picker.links.len().saturating_sub(1);
        self.link_picker.selected = self
            .link_picker
            .selected
            .saturating_add_signed(delta)
            .min(last);
    }

    /// `Enter` in the chooser: open the highlighted link and close.
    pub fn confirm_link_picker(&mut self) {
        let url = self
            .link_picker
            .links
            .get(self.link_picker.selected)
            .map(|link| link.url.clone());
        self.close_link_picker();
        if let Some(url) = url {
            self.open_url(&url);
        }
    }

    pub fn close_link_picker(&mut self) {
        self.link_picker = LinkPickerState::default();
        self.input_mode = InputMode::Normal;
    }
}
