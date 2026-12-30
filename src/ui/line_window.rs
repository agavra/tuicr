//! Cuts a very long line down to what a frame can show, before any span is
//! built from it. Without this a minified line is copied, split and measured
//! several times on every frame.
//!
//! Only lines over `MAX_HIGHLIGHT_LINE_BYTES` are cut. Those never carry syntax
//! spans, so a window is a plain substring of `DiffLine::content`. Shorter
//! lines are borrowed unchanged.

use std::borrow::Cow;
use std::ops::Range;

use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::model::DiffLine;
use crate::syntax::MAX_HIGHLIGHT_LINE_BYTES;
use crate::ui::text_utils::{SearchMatcher, SearchPattern, grapheme_cells};

/// Columns kept beyond each side of the viewport.
const MARGIN_COLS: usize = 8;
/// Wrapped rows kept beyond the viewport, so a word cut by the window end only
/// changes rows that are never drawn, and the line still measures as taller
/// than the viewport.
const MARGIN_ROWS: usize = 3;

/// How an unwrapped renderer counts columns while scrolling.
#[derive(Clone, Copy)]
pub(super) enum Panner {
    /// Unified `scroll_spans_by_width`: ratatui drops control characters.
    Unified,
    /// Side-by-side `pan_spans`: control characters and tabs take a column.
    SideBySide,
}

impl Panner {
    fn columns(self, grapheme: &str) -> usize {
        match self {
            Panner::Unified if grapheme.contains(char::is_control) => 0,
            _ => grapheme.width(),
        }
    }
}

/// The part of a line a frame can show.
#[derive(Clone, Copy)]
pub(super) enum Visible {
    /// Unwrapped. `lead` is the columns drawn before the content that scroll
    /// with it, and `width` the columns the horizontal scroll is clamped to.
    Pan {
        scroll_x: usize,
        width: usize,
        lead: usize,
        panner: Panner,
    },
    /// Wrapped at `width`, in a viewport `height` rows tall. Rows scroll by
    /// logical line, so only the first `height` rows of a line are drawn.
    Wrap { width: usize, height: usize },
}

impl Visible {
    pub(super) fn new(
        panner: Panner,
        wrap: bool,
        scroll_x: usize,
        width: usize,
        height: usize,
    ) -> Self {
        if wrap {
            Visible::Wrap { width, height }
        } else {
            Visible::Pan {
                scroll_x,
                width,
                lead: 0,
                panner,
            }
        }
    }

    pub(super) fn with_lead(self, lead: usize) -> Self {
        match self {
            Visible::Pan {
                scroll_x,
                width,
                panner,
                ..
            } => Visible::Pan {
                scroll_x,
                width,
                lead,
                panner,
            },
            wrap => wrap,
        }
    }
}

/// Columns of a windowed line that were cut off.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Cut {
    /// Columns cut before the window. The horizontal scroll still to apply to
    /// the window is `scroll_x - before`.
    pub before: usize,
    /// Columns cut on both sides: add it to the window's width to get the
    /// line's full width.
    pub total: usize,
}

pub(super) struct LineWindow<'a> {
    pub line: Cow<'a, DiffLine>,
    pub cut: Cut,
    /// Byte range of the source content the window holds, if it was cut.
    source: Option<(&'a str, Range<usize>)>,
}

impl<'a> LineWindow<'a> {
    pub(super) fn new(line: &'a DiffLine, visible: Visible) -> Self {
        let content = line.content.as_str();
        if !is_long(content) || line.highlighted_spans.is_some() {
            return Self {
                line: Cow::Borrowed(line),
                cut: Cut::default(),
                source: None,
            };
        }

        let (range, cut) = match visible {
            Visible::Pan {
                scroll_x,
                width,
                lead,
                panner,
            } => pan_window(content, scroll_x, width, lead, panner),
            Visible::Wrap { width, height } => {
                let end = wrap_prefix(content, width, height).len();
                let total = columns(&content[end..]);
                (0..end, Cut { before: 0, total })
            }
        };
        Self {
            line: Cow::Owned(DiffLine {
                origin: line.origin,
                content: content[range.clone()].to_string(),
                raw_content: None,
                old_lineno: line.old_lineno,
                new_lineno: line.new_lineno,
                highlighted_spans: None,
                stage: line.stage,
            }),
            cut,
            source: Some((content, range)),
        }
    }

    /// Word-diff ranges of the source line, moved into the window.
    pub(super) fn changed<'c>(
        &self,
        changed: Option<&'c [Range<usize>]>,
    ) -> Option<Cow<'c, [Range<usize>]>> {
        let changed = changed?;
        Some(match &self.source {
            None => Cow::Borrowed(changed),
            Some((_, window)) => Cow::Owned(
                clip_ranges(changed.iter().map(|r| (r.start, r.end)), window)
                    .map(|(start, end)| start..end)
                    .collect(),
            ),
        })
    }

    /// `search`, rebound to match the window's text against the whole source
    /// line, so anchors and matches crossing the window edges still paint.
    pub(super) fn search<'m>(
        &'m self,
        search: Option<(&'m SearchPattern, Style)>,
    ) -> Option<(WindowMatcher<'m>, Style)> {
        let (pattern, style) = search?;
        let source = self.source.as_ref().map(|(text, range)| (*text, range));
        Some((WindowMatcher { pattern, source }, style))
    }
}

/// `LineWindow::search` in the form the renderers pass around.
pub(super) fn as_matcher<'a>(
    search: &'a Option<(WindowMatcher<'a>, Style)>,
) -> Option<(&'a dyn SearchMatcher, Style)> {
    search
        .as_ref()
        .map(|(matcher, style)| (matcher as &dyn SearchMatcher, *style))
}

pub(super) struct WindowMatcher<'a> {
    pattern: &'a SearchPattern,
    source: Option<(&'a str, &'a Range<usize>)>,
}

impl SearchMatcher for WindowMatcher<'_> {
    fn match_ranges(&self, text: &str) -> Vec<(usize, usize)> {
        match self.source {
            None => self.pattern.match_ranges(text),
            Some((source, window)) => {
                clip_ranges(self.pattern.match_ranges(source).into_iter(), window).collect()
            }
        }
    }
}

fn clip_ranges<'a>(
    ranges: impl Iterator<Item = (usize, usize)> + 'a,
    window: &'a Range<usize>,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    ranges
        .filter(|(start, end)| *start < window.end && *end > window.start)
        .map(|(start, end)| {
            (
                start.max(window.start) - window.start,
                end.min(window.end) - window.start,
            )
        })
}

/// `text.width()`, without the per-character walk for printable ASCII.
fn columns(text: &str) -> usize {
    if is_printable_ascii(text) {
        text.len()
    } else {
        text.width()
    }
}

fn is_long(content: &str) -> bool {
    #[cfg(test)]
    if tests::WINDOWING_OFF.get() {
        return false;
    }
    content.len() > MAX_HIGHLIGHT_LINE_BYTES
}

/// Printable ASCII: one byte is one column and one drawn cell.
fn is_printable_ascii(text: &str) -> bool {
    // Folding whole chunks lets this vectorize, unlike a short-circuiting `all`.
    text.as_bytes().chunks(64).all(|chunk| {
        chunk
            .iter()
            .fold(true, |ok, byte| ok & (byte.wrapping_sub(b' ') < 95))
    })
}

/// Byte offset and column of the last grapheme boundary at or before `col`.
fn boundary_at_col(text: &str, col: usize, panner: Panner) -> (usize, usize) {
    let mut at = 0;
    for (byte, grapheme) in text.grapheme_indices(true) {
        let cells = panner.columns(grapheme);
        if at + cells > col {
            return (byte, at);
        }
        at += cells;
    }
    (text.len(), at)
}

fn pan_window(
    content: &str,
    scroll_x: usize,
    width: usize,
    lead: usize,
    panner: Panner,
) -> (Range<usize>, Cut) {
    let ascii = is_printable_ascii(content);
    let full = if ascii {
        content.len()
    } else {
        content.width()
    };
    // The renderer clamps the scroll to the widest visible line, which is at
    // least this one, so the applied scroll is never left of this.
    let from_col = scroll_x
        .min(full.saturating_sub(width))
        .saturating_sub(lead + MARGIN_COLS);
    let needed = width + MARGIN_COLS;

    let (start, before, end, kept) = if ascii {
        let end = scroll_x.saturating_add(needed).min(content.len());
        (from_col, from_col, end, end - from_col)
    } else {
        let (start, before) = boundary_at_col(content, from_col, panner);
        let mut end = start;
        let mut col = before;
        // Control characters take a scroll column but draw no cell, so count
        // the cells drawn right of the scroll position separately.
        let mut drawn = 0;
        for grapheme in content[start..].graphemes(true) {
            if drawn >= needed {
                break;
            }
            if col >= scroll_x {
                drawn += grapheme_cells(grapheme);
                if grapheme == "\t" {
                    drawn -= 1;
                }
            }
            col += panner.columns(grapheme);
            end += grapheme.len();
        }
        (start, before, end, content[start..end].width())
    };
    let total = full.saturating_sub(kept);
    (start..end, Cut { before, total })
}

/// The start of a long `text` that fills more than `height` rows when wrapped
/// at `width`. Short text, and any text before the viewport is known, is
/// returned whole.
pub(super) fn wrap_prefix(text: &str, width: usize, height: usize) -> &str {
    if !is_long(text) || height == 0 {
        return text;
    }
    let target = width.max(1).saturating_mul(height + MARGIN_ROWS);
    let mut cells = 0;
    for (byte, grapheme) in text.grapheme_indices(true) {
        if cells >= target {
            return &text[..byte];
        }
        cells += grapheme_cells(grapheme);
    }
    text
}

#[cfg(test)]
mod tests;
