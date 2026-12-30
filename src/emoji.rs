//! GitHub emoji shortcodes (`:tada:`): lookup for comment-box completion, and
//! rendering to glyphs when comment bodies and PR descriptions are displayed.
//!
//! The unicode set is gemoji's, through the `emojis` crate. GitHub also has a
//! few image-only emoji with no unicode glyph; they complete by name and stay
//! text when displayed.

use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag};

/// GitHub's image-only emoji (in `GET /emojis` but not in gemoji's unicode set).
const GITHUB_CUSTOM: &[&str] = &[
    "accessibility",
    "atom",
    "basecamp",
    "basecampy",
    "bowtie",
    "copilot",
    "dependabot",
    "electron",
    "feelsgood",
    "finnadie",
    "fishsticks",
    "goberserk",
    "godmode",
    "hurtrealbad",
    "neckbeard",
    "octocat",
    "rage1",
    "rage2",
    "rage3",
    "rage4",
    "shipit",
    "suspect",
    "trollface",
];

/// Characters a shortcode is made of.
pub fn is_shortcode_char(c: char) -> bool {
    matches!(c, 'a'..='z' | '0'..='9' | '_' | '+' | '-')
}

/// Shortcodes containing `query`, prefix matches first, then shorter names,
/// with the glyph (`None` for GitHub's image-only emoji).
pub fn search(query: &str) -> Vec<(&'static str, Option<&'static str>)> {
    let mut hits: Vec<_> = emojis::iter()
        .flat_map(|e| e.shortcodes().map(move |name| (name, Some(e.as_str()))))
        .chain(GITHUB_CUSTOM.iter().map(|&name| (name, None)))
        .filter(|(name, _)| name.contains(query))
        .collect();
    hits.sort_by_key(|&(name, _)| (!name.starts_with(query), name.len(), name));
    hits
}

/// `text` with every known `:shortcode:` outside inline code and code blocks
/// replaced by its glyph. Unknown and image-only shortcodes stay as typed.
pub fn render_shortcodes(text: &str) -> Cow<'_, str> {
    let found = known_shortcodes(text);
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    let code = code_ranges(text);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (range, glyph) in found {
        if code.iter().any(|c| c.contains(&range.start)) {
            continue;
        }
        out.push_str(&text[last..range.start]);
        out.push_str(glyph);
        last = range.end;
    }
    if last == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[last..]);
    Cow::Owned(out)
}

/// Byte ranges of `:name:` with a unicode glyph, left to right.
fn known_shortcodes(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find(':').map(|i| from + i) {
        let name_len = text[open + 1..]
            .find(|c| !is_shortcode_char(c))
            .unwrap_or(text.len() - open - 1);
        let close = open + 1 + name_len;
        if name_len > 0 && text[close..].starts_with(':') {
            if let Some(emoji) = emojis::get_by_shortcode(&text[open + 1..close]) {
                found.push((open..close + 1, emoji.as_str()));
                from = close + 1;
                continue;
            }
            // The closing colon may open the next shortcode (`foo:tada:`).
            from = close;
        } else {
            from = open + 1;
        }
    }
    found
}

/// Byte ranges of inline code spans and code blocks in markdown `text`.
fn code_ranges(text: &str) -> Vec<Range<usize>> {
    Parser::new(text)
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))))
        .map(|(_, range)| range)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_render_known_shortcodes_as_glyphs() {
        assert_eq!(render_shortcodes("ship it :tada: :+1:"), "ship it 🎉 👍");
    }

    #[test]
    fn should_borrow_text_without_shortcodes() {
        assert!(matches!(
            render_shortcodes("no emoji: here"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn should_keep_unknown_and_image_only_shortcodes_as_text() {
        assert_eq!(
            render_shortcodes(":nope: :octocat: :tada:"),
            ":nope: :octocat: 🎉"
        );
    }

    #[test]
    fn should_not_render_inside_inline_code_or_code_blocks() {
        let text = "`:tada:` :tada:\n```\n:rocket:\n```\n:rocket:";
        assert_eq!(
            render_shortcodes(text),
            "`:tada:` 🎉\n```\n:rocket:\n```\n🚀"
        );
    }

    #[test]
    fn should_let_a_closing_colon_open_the_next_shortcode() {
        assert_eq!(render_shortcodes("12:30:tada:"), "12:30🎉");
        assert_eq!(render_shortcodes(":tada::tada:"), "🎉🎉");
    }

    #[test]
    fn should_rank_prefix_matches_before_substring_matches() {
        let names: Vec<_> = search("up").into_iter().map(|(n, _)| n).collect();
        assert_eq!(names[0], "up");
        let first_substring = names.iter().position(|n| !n.starts_with("up")).unwrap();
        assert!(
            names[first_substring..]
                .iter()
                .all(|n| !n.starts_with("up"))
        );
        assert!(names[first_substring..].contains(&"thumbsup"));
    }

    #[test]
    fn should_rank_shorter_prefix_matches_first() {
        let names: Vec<_> = search("thumbs").into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["thumbsup", "thumbsdown"]);
    }

    #[test]
    fn should_list_github_image_only_emoji_without_a_glyph() {
        assert_eq!(search("octoc"), [("octocat", None)]);
    }
}
