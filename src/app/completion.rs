//! Completion popup for the comment box: `:` opens emoji shortcodes and, in
//! PR mode, `@` opens users to mention.
//!
//! The popup and its keys know nothing about either source: a candidate
//! source maps the fragment typed after a sigil to [`CompletionItem`]s in
//! `comment_completion_candidates`.

use super::*;
use crate::forge::traits::MentionUser;

/// Fewest characters after `:` before the emoji popup opens.
const MIN_EMOJI_QUERY_LEN: usize = 2;

/// A character of a forge login: GitHub allows letters, digits and `-`;
/// GitLab and Gitea also `_` and `.`.
fn is_login_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// Result of the background `@` completion users fetch.
#[derive(Debug)]
pub struct MentionUsersEvent {
    /// Repository the users belong to; a result for another one is dropped.
    pub repository: ForgeRepository,
    pub result: std::result::Result<Vec<MentionUser>, String>,
}

/// One candidate in the comment completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// Text that replaces the typed fragment, sigil included.
    pub insert: String,
    /// Glyph shown before `insert`, when the candidate has one.
    pub glyph: Option<&'static str>,
    /// Text shown after `insert`, such as a user's display name.
    pub detail: Option<String>,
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
/// offset and the query typed after it, at least `min_query` characters. The
/// sigil must start a word (the buffer start or a character that is neither
/// alphanumeric, `_`, nor the sigil itself), so `12:30`, `std::fmt` and
/// `a@b` never trigger.
pub(crate) fn completion_fragment(
    text: &str,
    cursor: usize,
    sigil: char,
    is_query_char: fn(char) -> bool,
    min_query: usize,
) -> Option<(usize, &str)> {
    let before = text.get(..cursor)?;
    let query_start = before.trim_end_matches(is_query_char).len();
    let query = &before[query_start..];
    if !before[..query_start].ends_with(sigil) || query.chars().count() < min_query {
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
        let Some((start, items)) = self.comment_completion_candidates() else {
            self.comment_completion = None;
            self.comment_completion_dismissed = None;
            return;
        };
        if self.comment_completion_dismissed == Some(start) {
            return;
        }
        self.comment_completion_dismissed = None;
        self.comment_completion = (!items.is_empty()).then_some(CommentCompletion {
            start,
            items,
            selected: 0,
        });
    }

    /// The fragment before the cursor (sigil offset) and its candidates, or
    /// `None` outside a fragment. The first `@` in PR mode also starts the
    /// repository users fetch.
    fn comment_completion_candidates(&mut self) -> Option<(usize, Vec<CompletionItem>)> {
        if self.input_mode != InputMode::Comment || self.comment_vim_in_normal_mode() {
            return None;
        }
        let (text, cursor) = (&self.comment_buffer, self.comment_cursor);
        if let Some((start, query)) = completion_fragment(
            text,
            cursor,
            ':',
            crate::emoji::is_shortcode_char,
            MIN_EMOJI_QUERY_LEN,
        ) {
            let items = crate::emoji::search(query)
                .into_iter()
                .map(|(name, glyph)| CompletionItem {
                    insert: format!(":{name}:"),
                    glyph,
                    detail: None,
                })
                .collect();
            return Some((start, items));
        }
        let (start, query) = completion_fragment(text, cursor, '@', is_login_char, 0)?;
        let query = query.to_lowercase();
        let DiffSource::PullRequest(pr) = &self.diff_source else {
            return None;
        };
        self.fetch_mention_users_once(pr.key.repository.clone());
        Some((start, self.mention_items(&query)))
    }

    /// `@` candidates matching `query` (lowercase): logins starting with it
    /// first, then logins or display names containing it. Within each group
    /// the PR's participants come before the repository's other users.
    fn mention_items(&self, query: &str) -> Vec<CompletionItem> {
        let name_of = |login: &str| {
            self.mention_users
                .iter()
                .find(|user| user.login.eq_ignore_ascii_case(login))
                .and_then(|user| user.name.as_deref())
        };
        let participants = self
            .mention_participants()
            .into_iter()
            .map(|login| (login, name_of(login)));
        let users = self
            .mention_users
            .iter()
            .map(|user| (user.login.as_str(), user.name.as_deref()));
        let mut seen = HashSet::new();
        let mut ranked: Vec<_> = participants
            .chain(users)
            .filter(|(login, _)| seen.insert(login.to_ascii_lowercase()))
            .filter_map(|(login, name)| {
                let lower = login.to_ascii_lowercase();
                let rank = if lower.starts_with(query) {
                    0
                } else if lower.contains(query)
                    || name.is_some_and(|name| name.to_lowercase().contains(query))
                {
                    1
                } else {
                    return None;
                };
                let item = CompletionItem {
                    insert: format!("@{login} "),
                    glyph: None,
                    detail: name.map(str::to_string),
                };
                Some((rank, item))
            })
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank); // stable: keeps participants first
        ranked.into_iter().map(|(_, item)| item).collect()
    }

    /// Logins of the open PR's participants already loaded: author,
    /// requested reviewers, reviewers, commenters and thread authors. Teams
    /// and names that are not logins (a bot) are left out.
    fn mention_participants(&self) -> Vec<&str> {
        let info = self.pr_info.as_ref();
        info.and_then(|info| info.details.author.as_deref())
            .into_iter()
            .chain(info.into_iter().flat_map(|info| {
                info.requested_reviewers
                    .iter()
                    .filter(|reviewer| !info.requested_teams.contains(reviewer))
                    .map(String::as_str)
                    .chain(
                        info.latest_reviews
                            .iter()
                            .filter_map(|r| r.author.as_deref()),
                    )
                    .chain(
                        info.issue_comments
                            .iter()
                            .filter_map(|c| c.author.as_deref()),
                    )
            }))
            .chain(
                self.forge_review_threads
                    .iter()
                    .flat_map(|thread| thread.comments.iter())
                    .filter_map(|comment| comment.author.as_deref()),
            )
            .chain(
                self.forge_review_summaries
                    .iter()
                    .filter_map(|summary| summary.author.as_deref()),
            )
            .filter(|login| !login.is_empty() && login.chars().all(is_login_char))
            .collect()
    }

    /// Start the background fetch of `repository`'s mentionable users, unless
    /// this session already fetched (or is fetching) them. Typing never waits
    /// for it: `poll_mention_users_events` adds the users when they land.
    fn fetch_mention_users_once(&mut self, repository: ForgeRepository) {
        if self.mention_users_repository.as_ref() == Some(&repository) {
            return;
        }
        self.mention_users_repository = Some(repository.clone());
        self.mention_users.clear();
        self.mention_users_rx = None;

        #[cfg(test)]
        if super::pr::pr_bg_spawn_suppressed() {
            return;
        }

        let local_checkout = self
            .forge_backend
            .as_deref()
            .and_then(|b| b.local_checkout_path());
        let forge_options = self.forge_backend_options;
        let (tx, rx) = std::sync::mpsc::channel();
        self.mention_users_rx = Some(rx);
        std::thread::spawn(move || {
            let backend = create_forge_backend(&repository, local_checkout, forge_options);
            let result = backend
                .list_mentionable_users(&repository)
                .map_err(|e| e.to_string());
            let _ = tx.send(MentionUsersEvent { repository, result });
        });
    }

    /// Apply the background users fetch: an open `@` popup gains the users,
    /// keeping its selection. A result for another repository is dropped.
    pub fn poll_mention_users_events(&mut self) {
        let Some(rx) = self.mention_users_rx.as_ref() else {
            return;
        };
        let event = match rx.try_recv() {
            Ok(event) => event,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.mention_users_rx = None;
                return;
            }
        };
        self.mention_users_rx = None;
        if self.mention_users_repository.as_ref() != Some(&event.repository) {
            return;
        }
        match event.result {
            Ok(users) => {
                self.mention_users = users;
                let selected = self
                    .comment_completion
                    .as_ref()
                    .map(|c| c.items[c.selected].insert.clone());
                self.refresh_comment_completion();
                if let (Some(selected), Some(completion)) =
                    (selected, self.comment_completion.as_mut())
                {
                    completion.selected = completion
                        .items
                        .iter()
                        .position(|item| item.insert == selected)
                        .unwrap_or(0);
                }
            }
            Err(e) => self.set_warning(format!("Could not load users to @mention: {e}")),
        }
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
        completion_fragment(
            text,
            text.len(),
            ':',
            is_shortcode_char,
            MIN_EMOJI_QUERY_LEN,
        )
    }

    fn mention(text: &str) -> Option<(usize, &str)> {
        completion_fragment(text, text.len(), '@', is_login_char, 0)
    }

    #[test]
    fn should_open_mentions_right_after_the_sigil_at_word_start() {
        assert_eq!(mention("@"), Some((0, "")));
        assert_eq!(mention("thanks @al"), Some((7, "al")));
        assert_eq!(mention("(@octo-cat"), Some((1, "octo-cat")));
        assert_eq!(mention("mail a@b"), None);
        assert_eq!(mention("@al "), None);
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
            completion_fragment(":tada", 3, ':', is_shortcode_char, MIN_EMOJI_QUERY_LEN),
            Some((0, "ta"))
        );
    }
}
