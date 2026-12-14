//! Completion popup for the comment box: `:` opens emoji shortcodes.
//!
//! The popup and its keys know nothing about emoji: a candidate source maps
//! the fragment typed after a sigil to [`CompletionItem`]s, so another sigil
//! (`@` mentions) only adds a branch to `refresh_comment_completion`.

use super::*;

/// Fewest characters after the sigil before the popup opens.
const MIN_QUERY_LEN: usize = 2;

/// One candidate in the comment completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// Text that replaces the typed fragment, sigil included.
    pub insert: String,
    /// Glyph shown before `insert`, when the candidate has one.
    pub glyph: Option<&'static str>,
}

/// The open completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentCompletion {
    /// Byte offset of the sigil in `comment_buffer`; the fragment runs to the cursor.
    pub start: usize,
    pub items: Vec<CompletionItem>,
    pub selected: usize,
}

/// The fragment that `sigil` opens and the cursor ends: the sigil's byte
/// offset and the query typed after it. The sigil must start a word (the
/// buffer start or a character that is neither alphanumeric, `_`, nor the
/// sigil itself), so `12:30`, `std::fmt` and `a@b` never trigger.
pub(crate) fn completion_fragment(
    text: &str,
    cursor: usize,
    sigil: char,
    is_query_char: fn(char) -> bool,
) -> Option<(usize, &str)> {
    let before = text.get(..cursor)?;
    let query_start = before.trim_end_matches(is_query_char).len();
    let query = &before[query_start..];
    if !before[..query_start].ends_with(sigil) || query.chars().count() < MIN_QUERY_LEN {
        return None;
    }
    let start = query_start - sigil.len_utf8();
    let word_start = before[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == sigil));
    word_start.then_some((start, query))
}

impl App {
    /// Open, filter or close the popup from the text before the cursor. Runs
    /// after every edit or cursor move in the comment box.
    pub fn refresh_comment_completion(&mut self) {
        let fragment = (self.input_mode == InputMode::Comment
            && !self.comment_vim_in_normal_mode())
        .then(|| {
            completion_fragment(
                &self.comment_buffer,
                self.comment_cursor,
                ':',
                crate::emoji::is_shortcode_char,
            )
        })
        .flatten();
        let Some((start, query)) = fragment else {
            self.comment_completion = None;
            self.comment_completion_dismissed = None;
            return;
        };
        if self.comment_completion_dismissed == Some(start) {
            return;
        }
        self.comment_completion_dismissed = None;
        let items: Vec<_> = crate::emoji::search(query)
            .into_iter()
            .map(|(name, glyph)| CompletionItem {
                insert: format!(":{name}:"),
                glyph,
            })
            .collect();
        self.comment_completion = (!items.is_empty()).then_some(CommentCompletion {
            start,
            items,
            selected: 0,
        });
    }

    /// Move the popup selection by `delta`, wrapping at either end.
    pub fn move_comment_completion(&mut self, delta: isize) {
        if let Some(completion) = self.comment_completion.as_mut() {
            let len = completion.items.len() as isize;
            completion.selected = (completion.selected as isize + delta).rem_euclid(len) as usize;
        }
    }

    /// Replace the typed fragment with the selected candidate and close the popup.
    pub fn accept_comment_completion(&mut self) {
        let Some(completion) = self.comment_completion.take() else {
            return;
        };
        let insert = &completion.items[completion.selected].insert;
        if let Some(editor) = self.comment_vim_editor.as_mut() {
            let typed = self.comment_buffer[completion.start..self.comment_cursor]
                .chars()
                .count();
            (self.comment_buffer, self.comment_cursor) =
                editor.replace_before_cursor(typed, insert);
        } else {
            self.comment_buffer
                .replace_range(completion.start..self.comment_cursor, insert);
            self.comment_cursor = completion.start + insert.len();
        }
    }

    /// Close the popup until the cursor leaves this fragment.
    pub fn dismiss_comment_completion(&mut self) {
        if let Some(completion) = self.comment_completion.take() {
            self.comment_completion_dismissed = Some(completion.start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emoji::is_shortcode_char;

    fn fragment(text: &str) -> Option<(usize, &str)> {
        completion_fragment(text, text.len(), ':', is_shortcode_char)
    }

    #[test]
    fn should_find_fragment_after_sigil_at_word_start() {
        assert_eq!(fragment(":ta"), Some((0, "ta")));
        assert_eq!(fragment("ship (:ta"), Some((6, "ta")));
        assert_eq!(fragment("世界 :+1"), Some((7, "+1")));
    }

    #[test]
    fn should_need_two_query_characters() {
        assert_eq!(fragment("ship :t"), None);
        assert_eq!(fragment("ship :"), None);
    }

    #[test]
    fn should_not_trigger_inside_words_times_or_paths() {
        assert_eq!(fragment("a:ta"), None);
        assert_eq!(fragment("12:30"), None);
        assert_eq!(fragment("std::fmt"), None);
    }

    #[test]
    fn should_close_on_closing_colon_or_other_characters() {
        assert_eq!(fragment(":tada:"), None);
        assert_eq!(fragment(":tada "), None);
        assert_eq!(fragment(":Tad"), None);
    }

    #[test]
    fn should_only_read_text_before_the_cursor() {
        assert_eq!(
            completion_fragment(":tada", 3, ':', is_shortcode_char),
            Some((0, "ta"))
        );
    }
}
