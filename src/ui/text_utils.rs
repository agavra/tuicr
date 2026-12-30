use ratatui::{buffer::CellWidth, style::Style, text::Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Longest prefix of `s` whose display width is at most `budget`, cut on
/// grapheme boundaries. Per-char widths would count a VS16 emoji as one cell
/// although terminals draw two.
pub(super) fn prefix_within_width(s: &str, budget: usize) -> &str {
    let mut used = 0;
    let mut end = 0;
    for g in s.graphemes(true) {
        let w = g.width();
        if used + w > budget {
            break;
        }
        used += w;
        end += g.len();
    }
    &s[..end]
}

pub(super) fn truncate_str(s: &str, max_width: usize) -> String {
    if s.width() <= max_width {
        return s.to_string();
    }
    let kept = prefix_within_width(s, max_width.saturating_sub(3));
    format!("{kept}...")
}

/// Truncate or pad a string to exactly `width` display cells, so wide glyphs
/// (CJK, emoji) do not push the next column out of line. Columns too narrow
/// for `...` keep only what fits.
pub(super) fn truncate_or_pad(s: &str, width: usize) -> String {
    let s_width = s.width();
    if s_width <= width {
        return format!("{s}{}", " ".repeat(width - s_width));
    }
    let ellipsis = if width < 3 { "" } else { "..." };
    let kept = prefix_within_width(s, width - ellipsis.len());
    // A wide glyph that did not fit leaves the cell short; pad it back.
    let pad = width.saturating_sub(kept.width() + ellipsis.len());
    format!("{kept}{ellipsis}{}", " ".repeat(pad))
}

/// Truncate or pad highlighted spans to a specific display width
/// Uses unicode width to properly handle wide characters (CJK, emoji, etc.)
/// Returns a vector of spans that fits exactly within the width
pub(super) fn truncate_or_pad_spans(
    spans: &[(Style, String)],
    width: usize,
    base_style: Style,
) -> Vec<Span<'static>> {
    // Count total display width
    let total_width: usize = spans.iter().map(|(_, text)| text.width()).sum();

    if total_width > width {
        // Need to truncate
        let mut result = Vec::new();
        let mut remaining = width.saturating_sub(3); // Reserve space for "..."
        let mut kept = 0;

        for (style, text) in spans {
            if remaining == 0 {
                break;
            }

            let text_width = text.width();
            if text_width <= remaining {
                result.push(Span::styled(text.clone(), *style));
                remaining -= text_width;
                kept += text_width;
            } else {
                // Truncate this span character by character to fit remaining width
                let mut truncated = String::new();
                let mut current_width = 0;
                for c in text.chars() {
                    let char_width = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                    if current_width + char_width > remaining {
                        break;
                    }
                    truncated.push(c);
                    current_width += char_width;
                }
                if !truncated.is_empty() {
                    result.push(Span::styled(truncated, *style));
                }
                kept += current_width;
                remaining = 0;
            }
        }

        // Add ellipsis
        // A wide glyph that did not fit leaves the cell short; keep the row
        // exactly `width` wide so a column divider after it does not shift.
        let ellipsis = format!("...{}", " ".repeat(width.saturating_sub(kept + 3)));
        result.push(Span::styled(ellipsis, base_style));
        result
    } else if total_width < width {
        // Need to pad
        let mut result: Vec<Span> = spans
            .iter()
            .map(|(style, text)| Span::styled(text.clone(), *style))
            .collect();

        // Add padding
        let padding = " ".repeat(width - total_width);
        result.push(Span::styled(padding, base_style));
        result
    } else {
        // Perfect fit
        spans
            .iter()
            .map(|(style, text)| Span::styled(text.clone(), *style))
            .collect()
    }
}

/// Truncate `path` to fit within `max_width` cells by dropping leading path
/// segments and prefixing with `…/`. Always keeps the basename intact; falls
/// back to suffix-truncating the basename only when the basename alone is
/// wider than `max_width`.
pub(super) fn truncate_path_smart(path: &str, max_width: usize) -> String {
    truncate_path_with_offset(path, max_width).0
}

/// Like `truncate_path_smart`, but also returns the character offset into
/// `path` where the kept content starts in the original string, and the
/// offset within the truncated string where that content begins.
///
/// This lets callers map match positions (character offsets in the full
/// path) to positions in the truncated string: for a match at position `p`,
/// if `p >= original_offset`, its position in the truncated string is
/// `truncated_content_offset + (p - original_offset)`; otherwise it was
/// truncated away.
pub(super) fn truncate_path_with_offset(path: &str, max_width: usize) -> (String, usize, usize) {
    if path.width() <= max_width {
        return (path.to_string(), 0, 0);
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return (path.to_string(), 0, 0);
    }

    // "…/tail" with n tail segments
    for n in (1..segments.len()).rev() {
        let tail = segments[segments.len() - n..].join("/");
        let candidate = format!("\u{2026}/{tail}");
        if candidate.width() <= max_width {
            let dropped = segments[..segments.len() - n].join("/");
            let original_offset = dropped.chars().count() + 1; // +1 for the "/"
            return (candidate, original_offset, 2); // content starts after "…"
        }
    }

    // Just basename
    let basename = segments.last().unwrap();
    let basename_byte_offset = path.rfind(basename).unwrap_or(path.len() - basename.len());
    let original_offset = path[..basename_byte_offset].chars().count();

    if basename.width() <= max_width {
        return (basename.to_string(), original_offset, 0);
    }

    // Basename alone is too wide: keep leading chars + …
    let kept = max_width.saturating_sub(1);
    let mut s = prefix_within_width(basename, kept).to_string();
    s.push('\u{2026}');
    (s, original_offset, 0)
}

/// A compiled diff search shared by navigation and rendering.
pub(crate) struct SearchPattern {
    regex: regex::Regex,
    literal_folded: Option<String>,
}

impl SearchPattern {
    pub(crate) fn new(source: &str) -> Result<Self, regex::Error> {
        let regex = regex::RegexBuilder::new(source)
            .case_insensitive(true)
            .build()?;
        // Preserve the existing Unicode folding for plain-text searches.
        // Never fold regex syntax: e.g. \\S and \\s have different meanings.
        let literal_folded = (!source.contains([
            '\\', '.', '*', '+', '?', '(', ')', '|', '[', ']', '{', '}', '^', '$',
        ]))
        .then(|| fold_for_search(source));
        Ok(Self {
            regex,
            literal_folded,
        })
    }

    pub(crate) fn as_str(&self) -> &str {
        self.regex.as_str()
    }

    pub(crate) fn is_match(&self, text: &str) -> bool {
        match &self.literal_folded {
            Some(needle) => contains_fold(text, needle),
            None => self.regex.is_match(text),
        }
    }

    fn ranges(&self, text: &str) -> Vec<(usize, usize)> {
        match &self.literal_folded {
            Some(needle) => search_match_ranges(text, needle),
            None => merge_touching_ranges(
                self.regex
                    .find_iter(text)
                    .filter(|m| !m.is_empty())
                    .map(|m| (m.start(), m.end())),
            ),
        }
    }
}

fn fold_char(ch: char) -> impl Iterator<Item = char> {
    ch.to_lowercase().map(|c| if c == 'ς' { 'σ' } else { c })
}

pub(crate) fn fold_for_search(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for ch in text.chars() {
        folded.extend(fold_char(ch));
    }
    folded
}

pub(crate) fn contains_fold(text: &str, needle_folded: &str) -> bool {
    if needle_folded.is_empty() || text.is_empty() {
        return false;
    }
    if text.is_ascii() {
        let needle = needle_folded.as_bytes();
        return text
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle));
    }
    fold_for_search(text).contains(needle_folded)
}

fn search_match_ranges(text: &str, needle_lower: &str) -> Vec<(usize, usize)> {
    if needle_lower.is_empty() || text.is_empty() {
        return Vec::new();
    }

    if text.is_ascii() {
        let lower = text.to_ascii_lowercase();
        return merge_touching_ranges(
            lower
                .match_indices(needle_lower)
                .map(|(start, _)| (start, start + needle_lower.len())),
        );
    }

    let lower = fold_for_search(text);
    if !lower.contains(needle_lower) {
        return Vec::new();
    }

    let mut owner: Vec<usize> = Vec::with_capacity(lower.len() + 1);
    for (orig_idx, ch) in text.char_indices() {
        for lowered in fold_char(ch) {
            for _ in 0..lowered.len_utf8() {
                owner.push(orig_idx);
            }
        }
    }
    owner.push(text.len());

    merge_touching_ranges(lower.match_indices(needle_lower).map(|(start, _)| {
        let end = start + needle_lower.len();
        let orig_start = owner[start];
        let mut orig_end = owner[end];
        if end < lower.len() && owner[end] == owner[end - 1] {
            let ch = text[orig_end..]
                .chars()
                .next()
                .expect("owner offsets are char boundaries");
            orig_end += ch.len_utf8();
        }
        (orig_start, orig_end)
    }))
}

fn merge_touching_ranges(matches: impl Iterator<Item = (usize, usize)>) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (start, end) in matches {
        match ranges.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => ranges.push((start, end)),
        }
    }
    ranges
}

pub(super) trait SearchMatcher {
    fn match_ranges(&self, text: &str) -> Vec<(usize, usize)>;
}

impl SearchMatcher for str {
    fn match_ranges(&self, text: &str) -> Vec<(usize, usize)> {
        search_match_ranges(text, self)
    }
}

impl SearchMatcher for SearchPattern {
    fn match_ranges(&self, text: &str) -> Vec<(usize, usize)> {
        self.ranges(text)
    }
}

pub(super) fn apply_search_highlight_pairs<P: SearchMatcher + ?Sized>(
    pairs: &[(Style, String)],
    pattern: &P,
    highlight: Style,
) -> Option<Vec<(Style, String)>> {
    let text: String = pairs.iter().map(|(_, t)| t.as_str()).collect();
    let ranges = pattern.match_ranges(&text);
    if ranges.is_empty() {
        return None;
    }
    Some(split_pairs_at_ranges(pairs, ranges, highlight))
}

pub(super) fn apply_search_highlight_text<P: SearchMatcher + ?Sized>(
    text: &str,
    style: Style,
    pattern: &P,
    highlight: Style,
) -> Option<Vec<(Style, String)>> {
    let ranges = pattern.match_ranges(text);
    if ranges.is_empty() {
        return None;
    }
    Some(split_pairs_at_ranges(
        &[(style, text.to_string())],
        ranges,
        highlight,
    ))
}

/// Patch `emphasis` over the byte `ranges` of the pairs' joined text, the
/// changed words found by `word_diff`. The ranges index `DiffLine::content`,
/// so pairs whose text does not line up with them are returned unchanged
/// rather than split mid-character.
pub(super) fn apply_word_emphasis_pairs(
    pairs: Vec<(Style, String)>,
    ranges: &[std::ops::Range<usize>],
    emphasis: Style,
) -> Vec<(Style, String)> {
    let text: String = pairs.iter().map(|(_, t)| t.as_str()).collect();
    let fits = ranges.iter().all(|r| {
        r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)
    });
    if ranges.is_empty() || !fits {
        return pairs;
    }
    let ranges = ranges.iter().map(|r| (r.start, r.end)).collect();
    split_pairs_at_ranges(&pairs, ranges, emphasis)
}

/// `apply_word_emphasis_pairs` over spans.
pub(super) fn apply_word_emphasis_spans(
    spans: Vec<Span<'static>>,
    ranges: &[std::ops::Range<usize>],
    emphasis: Style,
) -> Vec<Span<'static>> {
    let pairs = spans
        .into_iter()
        .map(|span| (span.style, span.content.into_owned()))
        .collect();
    apply_word_emphasis_pairs(pairs, ranges, emphasis)
        .into_iter()
        .map(|(style, text)| Span::styled(text, style))
        .collect()
}

pub(super) fn apply_search_highlight_spans<P: SearchMatcher + ?Sized>(
    spans: Vec<Span<'static>>,
    pattern: &P,
    highlight: Style,
) -> Vec<Span<'static>> {
    let text: String = spans.iter().map(|span| span.content.as_ref()).collect();
    let ranges = pattern.match_ranges(&text);
    if ranges.is_empty() {
        return spans;
    }
    let pairs: Vec<(Style, String)> = spans
        .into_iter()
        .map(|span| (span.style, span.content.into_owned()))
        .collect();
    split_pairs_at_ranges(&pairs, ranges, highlight)
        .into_iter()
        .map(|(style, text)| Span::styled(text, style))
        .collect()
}

/// Widen byte `ranges` over the pairs' joined text to whole graphemes. A
/// cluster split across spans (`#` out of a keycap) is measured and drawn as
/// its parts, which take different cells than the whole.
fn align_to_graphemes(
    pairs: &[(Style, String)],
    ranges: Vec<(usize, usize)>,
) -> Vec<(usize, usize)> {
    if pairs.iter().all(|(_, text)| text.is_ascii()) {
        return ranges;
    }
    let text: String = pairs.iter().map(|(_, t)| t.as_str()).collect();
    let bounds: Vec<usize> = text
        .grapheme_indices(true)
        .map(|(byte, _)| byte)
        .chain([text.len()])
        .collect();
    merge_touching_ranges(ranges.into_iter().map(|(start, end)| {
        let start = bounds[bounds.partition_point(|&b| b <= start) - 1];
        let end = bounds[bounds.partition_point(|&b| b < end).min(bounds.len() - 1)];
        (start, end)
    }))
}

fn split_pairs_at_ranges(
    pairs: &[(Style, String)],
    ranges: Vec<(usize, usize)>,
    highlight: Style,
) -> Vec<(Style, String)> {
    let mut out: Vec<(Style, String)> = Vec::new();
    let mut ranges = align_to_graphemes(pairs, ranges).into_iter().peekable();
    let mut span_start = 0;
    for (style, text) in pairs {
        if text.is_empty() {
            out.push((*style, String::new()));
            continue;
        }
        let span_end = span_start + text.len();
        let mut cursor = span_start;
        while cursor < span_end {
            while ranges.peek().is_some_and(|&(_, end)| end <= cursor) {
                ranges.next();
            }
            match ranges.peek().copied() {
                Some((start, end)) if start < span_end => {
                    if start > cursor {
                        out.push((
                            *style,
                            text[cursor - span_start..start - span_start].to_string(),
                        ));
                        cursor = start;
                    }
                    let segment_end = end.min(span_end);
                    out.push((
                        style.patch(highlight),
                        text[cursor - span_start..segment_end - span_start].to_string(),
                    ));
                    cursor = segment_end;
                }
                _ => {
                    out.push((*style, text[cursor - span_start..].to_string()));
                    cursor = span_end;
                }
            }
        }
        span_start = span_end;
    }
    out
}

/// Cells one grapheme cluster takes when ratatui draws it. Tabs count as one
/// cell, as they always have in `wrap_spans`; other control characters are
/// not drawn at all.
pub(super) fn grapheme_cells(grapheme: &str) -> usize {
    if grapheme == "\t" {
        1
    } else if grapheme.contains(char::is_control) {
        0
    } else {
        usize::from(grapheme.cell_width())
    }
}

/// Cells `text` takes when ratatui draws it.
fn text_cells(text: &str) -> usize {
    text.graphemes(true).map(grapheme_cells).sum()
}

/// `text` from char `start` on.
fn chars_from(text: &str, start: usize) -> &str {
    let byte = text
        .char_indices()
        .nth(start)
        .map_or(text.len(), |(b, _)| b);
    &text[byte..]
}

/// Cell column of char `offset` on a row of `text` that starts at char
/// `row_start`. An offset inside a grapheme cluster resolves to the start of
/// that cluster.
pub(crate) fn col_of_char(text: &str, row_start: usize, offset: usize) -> usize {
    let mut char_idx = row_start;
    let mut col = 0;
    for grapheme in chars_from(text, row_start).graphemes(true) {
        char_idx += grapheme.chars().count();
        if char_idx > offset {
            break;
        }
        col += grapheme_cells(grapheme);
    }
    col
}

/// Char offset of the grapheme cluster drawn at cell `col` on the row of
/// `text` spanning chars `[start, end)`, or `end` past the row's last cell.
/// Every cell of a wide cluster maps to the cluster's first char.
pub(crate) fn char_at_col(text: &str, (start, end): (usize, usize), col: usize) -> usize {
    let mut char_idx = start;
    let mut cluster_col = 0;
    for grapheme in chars_from(text, start).graphemes(true) {
        if char_idx >= end {
            break;
        }
        let cells = grapheme_cells(grapheme);
        if cells > 0 && col < cluster_col + cells {
            return char_idx;
        }
        cluster_col += cells;
        char_idx += grapheme.chars().count();
    }
    end
}

/// Char range `[start, end)` of `text` on each row when it is cut every
/// `width` cells, keeping grapheme clusters whole.
pub(crate) fn fixed_width_row_char_ranges(text: &str, width: usize) -> Vec<(usize, usize)> {
    let width = width.max(1);
    let mut ranges = Vec::new();
    let (mut start, mut end, mut row_cells) = (0, 0, 0);
    for grapheme in text.graphemes(true) {
        let cells = grapheme_cells(grapheme);
        if row_cells + cells > width && end > start {
            ranges.push((start, end));
            start = end;
            row_cells = 0;
        }
        row_cells += cells;
        end += grapheme.chars().count();
    }
    ranges.push((start, end));
    ranges
}

/// Char range `[start, end)` of `text` on each row `wrap_spans` breaks it into.
pub(crate) fn wrapped_row_char_ranges(text: &str, width: usize) -> Vec<(usize, usize)> {
    let mut start = 0;
    wrap_spans(&[Span::raw(text)], width)
        .iter()
        .map(|row| {
            let len: usize = row.iter().map(|span| span.content.chars().count()).sum();
            let range = (start, start + len);
            start += len;
            range
        })
        .collect()
}

pub(super) fn wrap_spans_hanging<'a>(
    spans: &[Span<'a>],
    content_start: Option<usize>,
    width: usize,
) -> Vec<Vec<Span<'a>>> {
    let Some((gutter, body)) = content_start.and_then(|start| spans.split_at_checked(start)) else {
        return wrap_spans(spans, width);
    };
    let indent: usize = gutter.iter().map(|span| span.content.width()).sum();
    if indent >= width {
        return wrap_spans(spans, width);
    }
    let mut rows = wrap_spans(body, width - indent);
    rows[0].splice(0..0, gutter.iter().cloned());
    for row in &mut rows[1..] {
        row.insert(0, Span::raw(" ".repeat(indent)));
    }
    rows
}

pub(super) fn wrap_spans<'a>(spans: &[Span<'a>], width: usize) -> Vec<Vec<Span<'a>>> {
    wrap_spans_lead(spans, 0, width)
}

/// Like `wrap_spans`, but the first `lead` graphemes (a gutter that flow-wrapping
/// keeps on the first row) do not count as content: a word that fits a fresh row but
/// not beside the gutter is broken across rows instead of leaving a gutter-only row.
pub(super) fn wrap_spans_lead<'a>(
    spans: &[Span<'a>],
    lead: usize,
    width: usize,
) -> Vec<Vec<Span<'a>>> {
    if width == 0 {
        return vec![spans.to_vec()];
    }
    if spans.is_empty() || spans.iter().all(|s| s.content.is_empty()) {
        return vec![vec![]];
    }
    let total: usize = spans.iter().map(|s| text_cells(&s.content)).sum();
    if total <= width {
        return vec![spans.to_vec()];
    }

    #[derive(Clone, Copy)]
    struct Item<'s> {
        grapheme: &'s str,
        style: Style,
        w: usize,
    }

    fn flush_unit<'s>(
        unit: &mut Vec<Item<'s>>,
        unit_w: &mut usize,
        current: &mut Vec<Item<'s>>,
        current_w: &mut usize,
        rows: &mut Vec<Vec<Item<'s>>>,
        width: usize,
        lead: usize,
    ) {
        if unit.is_empty() {
            return;
        }
        if *current_w + *unit_w <= width {
            current.append(unit);
            *current_w += *unit_w;
            *unit_w = 0;
            return;
        }
        // A row holding only whitespace would be pushed out as a blank row: fill it by
        // breaking the unit across rows instead, as an over-long word is.
        let current_is_blank = current
            .iter()
            .skip(if rows.is_empty() { lead } else { 0 })
            .all(|it| it.grapheme == " " || it.grapheme == "\t");
        if *unit_w <= width && !current_is_blank {
            rows.push(std::mem::take(current));
            *current_w = *unit_w;
            current.append(unit);
            *unit_w = 0;
            return;
        }
        let mut pos = 0;
        while pos < unit.len() {
            let remaining = width.saturating_sub(*current_w);
            let mut consumed = 0usize;
            let mut consumed_w = 0usize;
            for it in &unit[pos..] {
                if consumed_w + it.w > remaining {
                    break;
                }
                consumed_w += it.w;
                consumed += 1;
            }
            if consumed == 0 {
                if current.is_empty() {
                    current.push(unit[pos]);
                    pos += 1;
                }
                rows.push(std::mem::take(current));
                *current_w = 0;
            } else {
                current.extend_from_slice(&unit[pos..pos + consumed]);
                pos += consumed;
                *current_w += consumed_w;
                if pos < unit.len() {
                    rows.push(std::mem::take(current));
                    *current_w = 0;
                }
            }
        }
        unit.clear();
        *unit_w = 0;
    }

    let mut rows: Vec<Vec<Item>> = Vec::new();
    let mut current: Vec<Item> = Vec::new();
    let mut current_w: usize = 0;
    let mut word: Vec<Item> = Vec::new();
    let mut word_w: usize = 0;

    for span in spans {
        for grapheme in span.content.graphemes(true) {
            let w = grapheme_cells(grapheme);
            let item = Item {
                grapheme,
                style: span.style,
                w,
            };
            if grapheme == " " || grapheme == "\t" {
                flush_unit(
                    &mut word,
                    &mut word_w,
                    &mut current,
                    &mut current_w,
                    &mut rows,
                    width,
                    lead,
                );
                let mut ws = vec![item];
                let mut ws_w = w;
                flush_unit(
                    &mut ws,
                    &mut ws_w,
                    &mut current,
                    &mut current_w,
                    &mut rows,
                    width,
                    lead,
                );
            } else {
                word.push(item);
                word_w += w;
            }
        }
    }
    flush_unit(
        &mut word,
        &mut word_w,
        &mut current,
        &mut current_w,
        &mut rows,
        width,
        lead,
    );
    if !current.is_empty() || rows.is_empty() {
        rows.push(current);
    }

    rows.into_iter()
        .map(|row| {
            let mut out: Vec<Span<'a>> = Vec::new();
            let mut buf = String::new();
            let mut cur_style: Option<Style> = None;
            for it in row {
                match cur_style {
                    Some(s) if s == it.style => buf.push_str(it.grapheme),
                    _ => {
                        if let Some(s) = cur_style {
                            out.push(Span::styled(std::mem::take(&mut buf), s));
                        }
                        cur_style = Some(it.style);
                        buf.push_str(it.grapheme);
                    }
                }
            }
            if let Some(s) = cur_style {
                out.push(Span::styled(buf, s));
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn flatten<'a>(row: &[Span<'a>]) -> Vec<(Style, String)> {
        row.iter()
            .map(|s| (s.style, s.content.to_string()))
            .collect()
    }

    #[test]
    fn should_return_string_unchanged_when_within_max_len() {
        // given
        let s = "hello";
        // when
        let result = truncate_str(s, 10);
        // then
        assert_eq!(result, "hello");
    }

    #[test]
    fn should_truncate_ascii_string_with_ellipsis() {
        // given
        let s = "hello world this is long";
        // when
        let result = truncate_str(s, 10);
        // then
        assert_eq!(result, "hello w...");
    }

    #[test]
    fn should_truncate_vs16_clusters_by_display_width() {
        // given - 20 clusters of two cells each
        let s = "\u{26a0}\u{fe0f}".repeat(20);
        // when
        let out = truncate_str(&s, 10);
        // then
        assert!(out.width() <= 10, "{out:?}");
        assert!(out.ends_with("..."));
    }

    #[test]
    fn should_truncate_without_panicking_on_multibyte_chars() {
        // given - the exact string from the bug report
        let s = "Resolve \"SD : Envoi en validation manuelle après 3 rejet de la fiche employé\"";
        // when
        let result = truncate_str(s, 47);
        // then - should not panic and should end with "..."
        assert!(result.ends_with("..."));
        assert!(unicode_width::UnicodeWidthStr::width(result.as_str()) <= 47);
    }

    #[test]
    fn should_handle_string_of_only_multibyte_chars() {
        // given
        let s = "ééééééééé";
        // when
        let result = truncate_str(s, 5);
        // then
        assert_eq!(result, "éé...");
        assert!(unicode_width::UnicodeWidthStr::width(result.as_str()) <= 5);
    }

    #[test]
    fn truncate_path_with_offset_maps_match_positions_through_truncation() {
        // Path fits: no truncation, all offsets zero.
        let (out, orig, content) = truncate_path_with_offset("src/lib.rs", 20);
        assert_eq!((out.as_str(), orig, content), ("src/lib.rs", 0, 0));

        // Leading directory dropped: "…/tree.rs". "src/app/" (7 chars + "/")
        // is truncated away, so original_offset is 8 and the kept content
        // starts at cell 2 (after "…/").
        let (out, orig, content) = truncate_path_with_offset("src/app/tree.rs", 10);
        assert_eq!((out.as_str(), orig, content), ("…/tree.rs", 8, 2));

        // A match at original position 8 ('t' of tree.rs) lands on cell 2 of
        // the truncated string; position 14 ('s') lands on cell 8.
        let mapped = |p: usize| if p < 8 { None } else { Some(2 + (p - 8)) };
        assert_eq!(mapped(8), Some(2));
        assert_eq!(mapped(14), Some(8));

        // A match in the dropped prefix (e.g. position 5 in "app") is
        // truncated away.
        assert_eq!(mapped(5), None);

        // Basename alone too wide: kept leading chars + …, no directory
        // prefix dropped, so original_offset is 0 and content starts at 0.
        let (out, orig, content) = truncate_path_with_offset("averylongbasename.rs", 10);
        assert_eq!((out.as_str(), orig, content), ("averylong…", 0, 0));
    }

    #[test]
    fn should_fit_vs16_basename_within_path_budget() {
        // given - each warning sign + VS16 is two cells
        let path = format!("dir/{}", "\u{26a0}\u{fe0f}".repeat(40));
        // when
        let out = truncate_path_smart(&path, 20);
        // then
        assert!(out.width() <= 20, "{out:?} is {} cells", out.width());
    }

    #[test]
    fn should_truncate_or_pad_wide_chars_to_exact_display_width() {
        // given - titles of two-cell CJK glyphs, one short and one too long
        let short = "界".repeat(3);
        let long = "界".repeat(10);
        // when
        let padded = truncate_or_pad(&short, 10);
        let truncated = truncate_or_pad(&long, 10);
        // then - both take exactly ten cells, the long one with an ellipsis
        assert_eq!(padded, format!("{short}    "));
        assert_eq!(truncated, "界界界... ");
        assert_eq!(truncated.width(), 10);
    }

    #[test]
    fn should_not_overrun_columns_too_narrow_for_an_ellipsis() {
        // given - budgets of zero to two cells
        // when / then - each result is exactly the budget, with no "..."
        assert_eq!(truncate_or_pad("abc", 0), "");
        assert_eq!(truncate_or_pad("abc", 2), "ab");
        assert_eq!(truncate_or_pad("界界", 1), " ");
    }

    fn row_texts(rows: &[Vec<Span<'_>>]) -> Vec<String> {
        rows.iter()
            .map(|row| row.iter().map(|span| span.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn should_not_leave_a_blank_row_when_a_word_does_not_fit_after_the_indent() {
        // given an indented line whose first word fits a fresh row but not what is left
        let spans = [Span::raw("    abcde")];
        // when
        let rows = row_texts(&wrap_spans(&spans, 8));
        // then the word fills the indent row instead of leaving it blank
        assert_eq!(rows, vec!["    abcd", "e"]);
    }

    #[test]
    fn should_not_emit_a_whitespace_only_row_between_words() {
        // given a space that lands alone on a row before a word that does not fit beside it
        let spans = [Span::raw("aaa bbb")];
        // when
        let rows = row_texts(&wrap_spans(&spans, 3));
        // then no row is whitespace-only
        assert!(rows.iter().all(|row| !row.trim().is_empty()), "{rows:?}");
        assert_eq!(rows.concat(), "aaa bbb");
    }

    #[test]
    fn should_not_leave_a_gutter_only_row_when_the_word_does_not_fit_beside_it() {
        // given a gutter kept on the first row and a word that fits a fresh row only
        let spans = [Span::raw("  12 "), Span::raw("abcdefgh")];
        // when the gutter is declared as lead
        let rows = row_texts(&wrap_spans_lead(&spans, 5, 10));
        // then the word fills the rest of the first row
        assert_eq!(rows, vec!["  12 abcde", "fgh"]);
        // and without it the first row would hold the gutter alone
        assert_eq!(
            row_texts(&wrap_spans(&spans, 10)),
            vec!["  12 ", "abcdefgh"]
        );
    }

    #[test]
    fn should_pad_highlighted_spans_to_exact_width() {
        // given - highlighted spans from the syntax highlighter (which strips
        // the trailing \n that syntect includes). Short content gets padded
        // by truncate_or_pad_spans; the result must have exactly `width`
        // characters so the side-by-side separator stays aligned.
        let highlighter = crate::syntax::SyntaxHighlighter::default();
        let lines = vec!["let x = 1;".to_string()];
        let highlighted = highlighter
            .highlight_file_lines(std::path::Path::new("test.rs"), &lines)
            .unwrap();
        let spans = highlighted[0].as_ref().unwrap();

        let width = 80;

        // when
        let result = truncate_or_pad_spans(spans, width, Style::default());

        // then - total char count must equal the target width so each
        // side-by-side column is the same size
        let total_chars: usize = result.iter().map(|s| s.content.chars().count()).sum();
        assert_eq!(
            total_chars, width,
            "padded spans should have exactly {width} chars, got {total_chars}"
        );
    }

    #[test]
    fn should_highlight_regex_matches_across_syntax_spans_and_unicode_boundaries() {
        let red = Style::default().fg(Color::Red);
        let blue = Style::default().fg(Color::Blue);
        let hl = Style::default().bg(Color::Yellow);
        let pairs = vec![(red, "éfoo".to_string()), (blue, "12 bar34!".to_string())];
        let pattern = SearchPattern::new(r"(foo|bar)\d+").unwrap();
        assert!(pattern.is_match("éfoo12 bar34!"));
        assert_eq!(
            apply_search_highlight_pairs(&pairs, &pattern, hl).unwrap(),
            vec![
                (red, "é".to_string()),
                (red.patch(hl), "foo".to_string()),
                (blue.patch(hl), "12".to_string()),
                (blue, " ".to_string()),
                (blue.patch(hl), "bar34".to_string()),
                (blue, "!".to_string()),
            ]
        );
    }

    #[test]
    fn should_navigate_zero_width_regex_matches_without_painting_empty_ranges() {
        let pattern = SearchPattern::new(r"^|$").unwrap();
        assert!(pattern.is_match("hello"));
        assert!(pattern.ranges("hello").is_empty());
        let pattern = SearchPattern::new(r"^|foo").unwrap();
        assert_eq!(pattern.ranges("xfoo"), vec![(1, 4)]);
    }

    #[test]
    fn should_preserve_unicode_folding_for_plain_search_patterns() {
        for (text, query) in [("İstanbul", "i"), ("ΟΔΟΣ", "οδος")] {
            let pattern = SearchPattern::new(query).unwrap();
            assert!(pattern.is_match(text));
            assert!(!pattern.ranges(text).is_empty());
        }
    }

    #[test]
    fn should_highlight_case_insensitive_match_within_a_single_span() {
        let base = Style::default().fg(Color::Red);
        let hl = Style::default().bg(Color::Yellow);
        let pairs = vec![(base, "let Foo = foo;".to_string())];

        let result = apply_search_highlight_pairs(&pairs, "foo", hl).unwrap();

        assert_eq!(
            result,
            vec![
                (base, "let ".to_string()),
                (base.patch(hl), "Foo".to_string()),
                (base, " = ".to_string()),
                (base.patch(hl), "foo".to_string()),
                (base, ";".to_string()),
            ]
        );
    }

    #[test]
    fn should_highlight_match_spanning_multiple_spans() {
        let red = Style::default().fg(Color::Red);
        let blue = Style::default().fg(Color::Blue);
        let hl = Style::default().bg(Color::Yellow);
        let pairs = vec![(red, "hel".to_string()), (blue, "lo world".to_string())];

        let result = apply_search_highlight_pairs(&pairs, "hello", hl).unwrap();

        assert_eq!(
            result,
            vec![
                (red.patch(hl), "hel".to_string()),
                (blue.patch(hl), "lo".to_string()),
                (blue, " world".to_string()),
            ]
        );
    }

    #[test]
    fn should_return_none_when_nothing_matches() {
        let base = Style::default().fg(Color::Red);
        let pairs = vec![(base, "hello".to_string())];

        let result =
            apply_search_highlight_pairs(&pairs, "xyz", Style::default().bg(Color::Yellow));

        assert_eq!(result, None);
    }

    #[test]
    fn should_preserve_zero_width_spans_carrying_row_fill_styles() {
        let base = Style::default().fg(Color::Red);
        let eol = Style::default().bg(Color::Green);
        let hl = Style::default().bg(Color::Yellow);
        let pairs = vec![(base, "match".to_string()), (eol, String::new())];

        let result = apply_search_highlight_pairs(&pairs, "match", hl).unwrap();

        assert_eq!(
            result,
            vec![(base.patch(hl), "match".to_string()), (eol, String::new())]
        );
    }

    #[test]
    fn should_highlight_multibyte_content_on_char_boundaries() {
        let base = Style::default();
        let hl = Style::default().bg(Color::Yellow);
        let pairs = vec![(base, "héllo WÖRLD".to_string())];

        let result = apply_search_highlight_pairs(&pairs, "wörld", hl).unwrap();

        assert_eq!(
            result,
            vec![
                (base, "héllo ".to_string()),
                (base.patch(hl), "WÖRLD".to_string()),
            ]
        );
    }

    #[test]
    fn should_widen_matches_ending_inside_a_lowercase_expansion() {
        let base = Style::default();
        let hl = Style::default().bg(Color::Yellow);
        let pairs = vec![(base, "İstanbul".to_string())];

        let result = apply_search_highlight_pairs(&pairs, "i", hl).unwrap();

        assert_eq!(
            result,
            vec![
                (base.patch(hl), "İ".to_string()),
                (base, "stanbul".to_string()),
            ]
        );
    }

    #[test]
    fn should_keep_matcher_and_highlighter_in_agreement_on_folded_needles() {
        for (text, needle) in [
            ("ΟΔΟΣ τηλέφωνο", "οδος"),
            ("ΟΔΟΣ τηλέφωνο", "οδοσ"),
            ("İstanbul", "istanbul"),
            ("Straße", "strasse"),
            ("plain ASCII text", "ascii TEXT"),
            ("plain ASCII text", "missing"),
        ] {
            let folded = fold_for_search(needle);
            assert_eq!(
                contains_fold(text, &folded),
                !search_match_ranges(text, &folded).is_empty(),
                "matcher and highlighter disagree for text {text:?} needle {needle:?}",
            );
        }
    }

    #[test]
    fn should_match_both_sigma_spellings() {
        assert!(contains_fold("ΟΔΟΣ", &fold_for_search("οδος")));
        assert!(contains_fold("ΟΔΟΣ", &fold_for_search("οδοσ")));
        assert!(contains_fold("οδος", &fold_for_search("ΟΔΟΣ")));
        assert!(!search_match_ranges("ΟΔΟΣ", &fold_for_search("οδος")).is_empty());
    }

    #[test]
    fn should_keep_existing_foreground_when_highlight_is_background_only() {
        let base = Style::default().fg(Color::Cyan);
        let hl = Style::default().bg(Color::Yellow);
        let spans = vec![Span::styled("match".to_string(), base)];

        let result = apply_search_highlight_spans(spans, "match", hl);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].style.fg, Some(Color::Cyan));
        assert_eq!(result[0].style.bg, Some(Color::Yellow));
    }

    #[test]
    fn should_wrap_body_beside_gutter_with_blank_continuation_gutters() {
        let green = Style::default().fg(Color::Green);
        let blue = Style::default().fg(Color::Blue);
        let gutter = [Span::raw(" 1 "), Span::styled("▌ ", green)];
        for (body, width, expected) in [
            (
                "hello world foo",
                11,
                vec![" 1 ▌ hello ", "     world ", "     foo"],
            ),
            ("abcdefghij", 9, vec![" 1 ▌ abcd", "     efgh", "     ij"]),
            ("中文測試", 9, vec![" 1 ▌ 中文", "     測試"]),
            ("hello", 10, vec![" 1 ▌ hello"]),
            ("", 10, vec![" 1 ▌ "]),
        ] {
            let mut spans = gutter.to_vec();
            spans.push(Span::styled(body, blue));
            let rows = wrap_spans_hanging(&spans, Some(gutter.len()), width);
            let text: Vec<String> = rows
                .iter()
                .map(|row| row.iter().map(|span| span.content.as_ref()).collect())
                .collect();
            assert_eq!(text, expected);
            assert_eq!(rows[0][1].style, green);
            for row in rows {
                assert!(row.iter().map(|span| span.content.width()).sum::<usize>() <= width);
                if !body.is_empty() {
                    assert_eq!(row.last().unwrap().style, blue);
                }
            }
        }
    }

    #[test]
    fn should_fall_back_to_plain_wrapping() {
        let spans = [Span::raw(" 1 ▌ "), Span::raw("hello world")];
        for width in 0..=5 {
            assert_eq!(
                wrap_spans_hanging(&spans, Some(1), width),
                wrap_spans(&spans, width)
            );
        }
        for content_start in [None, Some(3)] {
            assert_eq!(
                wrap_spans_hanging(&spans, content_start, 8),
                wrap_spans(&spans, 8)
            );
        }
    }

    #[test]
    fn should_return_single_row_when_input_fits() {
        let spans = vec![Span::raw("hello")];
        let rows = wrap_spans(&spans, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(flatten(&rows[0]), vec![(Style::default(), "hello".into())]);
    }

    #[test]
    fn should_return_single_empty_row_for_empty_input() {
        let spans: Vec<Span> = vec![];
        let rows = wrap_spans(&spans, 10);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].is_empty());
    }

    #[test]
    fn should_return_single_empty_row_for_all_empty_span_contents() {
        let red = Style::default().fg(Color::Red);
        let spans = vec![Span::styled("", red), Span::raw("")];
        let rows = wrap_spans(&spans, 10);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].is_empty());
    }

    #[test]
    fn should_return_input_unchanged_when_width_is_zero() {
        let spans = vec![Span::raw("hello world")];
        let rows = wrap_spans(&spans, 0);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            flatten(&rows[0]),
            vec![(Style::default(), "hello world".into())]
        );
    }

    #[test]
    fn should_wrap_at_whitespace_word_boundary() {
        let spans = vec![Span::raw("hello world foo")];
        let rows = wrap_spans(&spans, 8);
        assert_eq!(rows.len(), 3);
        assert_eq!(flatten(&rows[0]), vec![(Style::default(), "hello ".into())]);
        assert_eq!(flatten(&rows[1]), vec![(Style::default(), "world ".into())]);
        assert_eq!(flatten(&rows[2]), vec![(Style::default(), "foo".into())]);
    }

    #[test]
    fn should_hard_split_a_word_longer_than_width() {
        let spans = vec![Span::raw("aaaaaaaaaa")];
        let rows = wrap_spans(&spans, 4);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][0].content, "aaaa");
        assert_eq!(rows[1][0].content, "aaaa");
        assert_eq!(rows[2][0].content, "aa");
    }

    #[test]
    fn should_preserve_styles_across_wrap_boundary() {
        let red = Style::default().fg(Color::Red);
        let blue = Style::default().fg(Color::Blue);
        let spans = vec![Span::styled("hello ", red), Span::styled("world", blue)];
        let rows = wrap_spans(&spans, 6);
        assert_eq!(rows.len(), 2);
        assert_eq!(flatten(&rows[0]), vec![(red, "hello ".into())]);
        assert_eq!(flatten(&rows[1]), vec![(blue, "world".into())]);
    }

    #[test]
    fn should_split_a_span_that_crosses_a_wrap_point() {
        let red = Style::default().fg(Color::Red);
        let spans = vec![Span::styled("hello world", red)];
        let rows = wrap_spans(&spans, 6);
        assert_eq!(rows.len(), 2);
        assert_eq!(flatten(&rows[0]), vec![(red, "hello ".into())]);
        assert_eq!(flatten(&rows[1]), vec![(red, "world".into())]);
    }

    #[test]
    fn should_merge_same_style_spans_into_one_when_wrapping() {
        let red = Style::default().fg(Color::Red);
        let spans = vec![Span::styled("he", red), Span::styled("llo", red)];
        let rows = wrap_spans(&spans, 3);
        assert_eq!(rows.len(), 2);
        assert_eq!(flatten(&rows[0]), vec![(red, "hel".into())]);
        assert_eq!(flatten(&rows[1]), vec![(red, "lo".into())]);
    }

    #[test]
    fn should_wrap_cjk_chars_by_display_width() {
        let spans = vec![Span::raw("中文測試")];
        let rows = wrap_spans(&spans, 5);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].content, "中文");
        assert_eq!(rows[1][0].content, "測試");
    }

    #[test]
    fn should_wrap_emoji_presentation_sequences_as_two_cells() {
        // given - U+2764 is one cell on its own; with U+FE0F it is drawn as two
        let spans = vec![Span::raw("❤\u{FE0F}❤\u{FE0F}")];
        // when
        let rows = wrap_spans(&spans, 3);
        // then
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].content, "❤\u{FE0F}");
        assert_eq!(rows[1][0].content, "❤\u{FE0F}");
    }

    #[test]
    fn should_not_split_zwj_sequences_across_rows() {
        // given
        let family = "👨\u{200D}👩\u{200D}👧";
        let spans = vec![Span::raw(format!("ab{family}"))];
        // when
        let rows = wrap_spans(&spans, 3);
        // then
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].content, "ab");
        assert_eq!(rows[1][0].content, family);
    }

    #[test]
    fn should_map_cells_to_the_grapheme_cluster_drawn_there() {
        // given - cells: 中 0-1, e+U+0301 2, family 3-4, ❤️ 5-6, x 7
        let text = "中e\u{301}👨\u{200D}👩\u{200D}👧❤\u{FE0F}x";
        let total = text.chars().count();
        // when
        let offsets: Vec<usize> = (0..9)
            .map(|col| char_at_col(text, (0, total), col))
            .collect();
        // then
        assert_eq!(offsets, [0, 0, 1, 3, 3, 8, 8, 10, 11]);
    }

    #[test]
    fn should_map_cells_relative_to_the_row_start() {
        // given - the row holds "文測" out of "中文測試"
        let text = "中文測試";
        // when
        let offsets: Vec<usize> = (0..5).map(|col| char_at_col(text, (1, 3), col)).collect();
        // then
        assert_eq!(offsets, [1, 1, 2, 2, 3]);
    }

    #[test]
    fn should_place_chars_at_the_cell_their_cluster_starts_on() {
        // given
        let text = "中e\u{301}👨\u{200D}👩\u{200D}👧❤\u{FE0F}x";
        // when
        let cols: Vec<usize> = (0..=11)
            .map(|offset| col_of_char(text, 0, offset))
            .collect();
        // then - offsets inside a cluster resolve to the cluster's first cell
        assert_eq!(cols, [0, 2, 2, 3, 3, 3, 3, 3, 5, 5, 7, 8]);
        assert_eq!(col_of_char("中文測試", 2, 4), 4);
    }

    #[test]
    fn should_cut_fixed_width_rows_by_cells_without_splitting_clusters() {
        assert_eq!(fixed_width_row_char_ranges("中文測試", 5), [(0, 2), (2, 4)]);
        assert_eq!(
            fixed_width_row_char_ranges("ae\u{301}bc", 2),
            [(0, 3), (3, 5)]
        );
        assert_eq!(fixed_width_row_char_ranges("中", 1), [(0, 1)]);
        assert_eq!(fixed_width_row_char_ranges("", 4), [(0, 0)]);
    }

    #[test]
    fn should_report_wrapped_row_ranges_in_chars_for_wide_text() {
        assert_eq!(wrapped_row_char_ranges("中文測試", 5), [(0, 2), (2, 4)]);
        assert_eq!(
            wrapped_row_char_ranges("ab👨\u{200D}👩\u{200D}👧", 3),
            [(0, 2), (2, 7)]
        );
    }

    #[test]
    fn should_emit_oversized_char_alone_when_width_is_one_and_char_is_wide() {
        let spans = vec![Span::raw("中")];
        let rows = wrap_spans(&spans, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0].content, "中");
    }

    #[test]
    fn should_treat_tab_as_whitespace_break() {
        let spans = vec![Span::raw("hello\tworld")];
        let rows = wrap_spans(&spans, 6);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].content, "hello\t");
        assert_eq!(rows[1][0].content, "world");
    }

    #[test]
    fn should_preserve_leading_whitespace_on_continuation_rows() {
        let spans = vec![Span::raw("foo   bar baz")];
        let rows = wrap_spans(&spans, 7);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].content, "foo   ");
        assert_eq!(rows[1][0].content, "bar baz");
    }

    #[test]
    fn should_handle_multibyte_utf8_char_boundaries_safely() {
        let spans = vec![Span::raw("ab中文cd")];
        let rows = wrap_spans(&spans, 4);
        assert_eq!(rows.len(), 2);
        for row in &rows {
            let w: usize = row.iter().map(|s| s.content.width()).sum();
            assert!(w <= 4, "row width {w} exceeds 4");
        }
        assert_eq!(rows[0][0].content, "ab中");
        assert_eq!(rows[1][0].content, "文cd");
    }
}
