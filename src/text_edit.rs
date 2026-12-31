//! UTF-8 aware text editing utilities.
//!
//! Provides cursor movement and text manipulation functions that correctly
//! handle multi-byte UTF-8 characters (CJK, emoji, etc.).

/// Find the byte position of the previous character boundary.
/// Returns 0 if already at the start.
pub fn prev_char_boundary(buffer: &str, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    let cursor = cursor.min(buffer.len());
    // Move back one byte at a time until we find a char boundary
    let mut pos = cursor - 1;
    while pos > 0 && !buffer.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Find the byte position of the next character boundary.
/// Returns buffer.len() if already at the end.
pub fn next_char_boundary(buffer: &str, cursor: usize) -> usize {
    if cursor >= buffer.len() {
        return buffer.len();
    }
    // Move forward one byte at a time until we find a char boundary
    let mut pos = cursor + 1;
    while pos < buffer.len() && !buffer.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

/// Delete the character before the cursor position, returning the new cursor position.
/// Handles multi-byte UTF-8 characters correctly.
pub fn delete_char_before(buffer: &mut String, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    let prev = prev_char_boundary(buffer, cursor);
    buffer.replace_range(prev..cursor, "");
    prev
}

/// Delete word before cursor, returning the new cursor position.
/// Handles multi-byte UTF-8 characters correctly.
pub fn delete_word_before(buffer: &mut String, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }

    let mut pos = cursor;

    // Skip whitespace backwards
    while pos > 0 {
        let prev = prev_char_boundary(buffer, pos);
        if let Some(ch) = buffer[prev..pos].chars().next()
            && !ch.is_whitespace()
        {
            break;
        }
        pos = prev;
    }

    // Skip non-whitespace backwards (the word itself)
    while pos > 0 {
        let prev = prev_char_boundary(buffer, pos);
        if let Some(ch) = buffer[prev..pos].chars().next()
            && ch.is_whitespace()
        {
            break;
        }
        pos = prev;
    }

    // Delete from pos to cursor
    buffer.replace_range(pos..cursor, "");
    pos
}

/// Delete from the cursor to the end of the next word, as readline's `Alt-d`
/// does: whitespace first, then the word. The cursor stays where it is.
/// Handles multi-byte UTF-8 characters correctly.
pub fn delete_word_after(buffer: &mut String, cursor: usize) {
    let rest = &buffer[cursor..];
    let word_start = rest
        .find(|c: char| !c.is_whitespace())
        .unwrap_or(rest.len());
    let word_len = rest[word_start..]
        .find(char::is_whitespace)
        .unwrap_or(rest.len() - word_start);
    buffer.replace_range(cursor..cursor + word_start + word_len, "");
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- prev_char_boundary tests --

    #[test]
    fn should_return_zero_when_at_start() {
        // given
        let s = "hello";

        // when
        let result = prev_char_boundary(s, 0);

        // then
        assert_eq!(result, 0);
    }

    #[test]
    fn should_find_prev_boundary_across_scripts() {
        // '좋' and '아' are 3 bytes; '🦀' is 4 bytes; "a좋b" is 1+3+1 bytes.
        assert_eq!("좋아".len(), 6);
        assert_eq!("🦀".len(), 4);
        for (label, s, cases) in [
            ("ascii", "hello", &[(5usize, 4usize), (3, 2), (1, 0)][..]),
            ("multibyte_char", "좋아", &[(6, 3), (3, 0)][..]),
            ("emoji", "🦀", &[(4, 0)][..]),
            ("mixed_content", "a좋b", &[(5, 4), (4, 1), (1, 0)][..]),
        ] {
            for (byte, expected) in cases {
                assert_eq!(
                    prev_char_boundary(s, *byte),
                    *expected,
                    "{label}: prev_char_boundary({s:?}, {byte})"
                );
            }
        }
    }

    // -- next_char_boundary tests --

    #[test]
    fn should_return_len_when_at_end() {
        // given
        let s = "hello";

        // when
        let result = next_char_boundary(s, 5);

        // then
        assert_eq!(result, 5);
    }

    #[test]
    fn should_find_next_boundary_across_scripts() {
        // '좋' and '아' are 3 bytes each; '🦀' is 4 bytes.
        for (label, s, cases) in [
            ("ascii", "hello", &[(0usize, 1usize), (2, 3), (4, 5)][..]),
            ("multibyte_char", "좋아", &[(0, 3), (3, 6)][..]),
            ("emoji", "🦀", &[(0, 4)][..]),
        ] {
            for (byte, expected) in cases {
                assert_eq!(
                    next_char_boundary(s, *byte),
                    *expected,
                    "{label}: next_char_boundary({s:?}, {byte})"
                );
            }
        }
    }

    // -- delete_char_before tests --

    #[test]
    fn should_delete_char_before_across_scripts() {
        for (label, input, cursor_in, expected_text, expected_cursor) in [
            ("ascii", "hello", 5usize, "hell", 4usize),
            ("multibyte_char", "좋아", 6, "좋", 3),
            ("multibyte_char_from_middle", "좋아요", 6, "좋요", 3),
            ("emoji", "hi🦀", 6, "hi", 2),
        ] {
            let mut s = String::from(input);
            let cursor = delete_char_before(&mut s, cursor_in);
            assert_eq!(s, expected_text, "{label}");
            assert_eq!(cursor, expected_cursor, "{label}");
        }
    }

    #[test]
    fn should_not_delete_when_at_start() {
        // given
        let mut s = String::from("hello");

        // when
        let cursor = delete_char_before(&mut s, 0);

        // then
        assert_eq!(s, "hello");
        assert_eq!(cursor, 0);
    }

    // -- delete_word_before tests --

    #[test]
    fn should_delete_ascii_word() {
        // given
        let mut s = String::from("hello world");

        // when
        let cursor = delete_word_before(&mut s, 11);

        // then
        assert_eq!(s, "hello ");
        assert_eq!(cursor, 6);
    }

    #[test]
    fn should_delete_multibyte_word() {
        // given
        let mut s = String::from("안녕 아가브라"); // 6 + 1 + 12 = 19 bytes

        // when
        let cursor = delete_word_before(&mut s, 19);

        // then
        assert_eq!(s, "안녕 ");
        assert_eq!(cursor, 7);
    }

    #[test]
    fn should_skip_trailing_whitespace_when_deleting_word() {
        // given
        let mut s = String::from("hello   ");

        // when
        let cursor = delete_word_before(&mut s, 8);

        // then
        assert_eq!(s, "");
        assert_eq!(cursor, 0);
    }

    #[test]
    fn should_not_delete_word_when_at_start() {
        // given
        let mut s = String::from("hello");

        // when
        let cursor = delete_word_before(&mut s, 0);

        // then
        assert_eq!(s, "hello");
        assert_eq!(cursor, 0);
    }

    // -- Integration tests --

    // -- delete_word_after tests --

    #[test]
    fn should_delete_word_after_cursor_zero_keeps_separator() {
        for (label, input, expected) in [
            ("ascii_keeps_following_space", "drop keep", " keep"),
            ("multibyte_word_keeps_following_space", "日本 語", " 語"),
        ] {
            let mut s = String::from(input);
            delete_word_after(&mut s, 0);
            assert_eq!(s, expected, "{label}");
        }
    }

    #[test]
    fn should_skip_leading_whitespace_when_deleting_word_after() {
        let mut s = String::from("a  drop keep");

        delete_word_after(&mut s, 1);

        assert_eq!(s, "a keep");
    }

    #[test]
    fn should_delete_across_newline_to_next_word() {
        let mut s = String::from("end\nnext word");

        delete_word_after(&mut s, 3);

        assert_eq!(s, "end word");
    }

    #[test]
    fn should_not_delete_word_after_when_at_end() {
        let mut s = String::from("hello");

        delete_word_after(&mut s, 5);

        assert_eq!(s, "hello");
    }

    #[test]
    fn should_navigate_multibyte_string_correctly() {
        // given
        let s = "좋아요"; // 9 bytes, 3 chars

        // when - navigate right through all chars
        let mut cursor = 0;
        cursor = next_char_boundary(s, cursor);
        assert_eq!(cursor, 3);
        cursor = next_char_boundary(s, cursor);
        assert_eq!(cursor, 6);
        cursor = next_char_boundary(s, cursor);
        assert_eq!(cursor, 9);

        // when - navigate left through all chars
        cursor = prev_char_boundary(s, cursor);
        assert_eq!(cursor, 6);
        cursor = prev_char_boundary(s, cursor);
        assert_eq!(cursor, 3);
        cursor = prev_char_boundary(s, cursor);
        assert_eq!(cursor, 0);
    }

    #[test]
    fn should_handle_insert_delete_roundtrip() {
        // given
        let mut s = String::new();
        let mut cursor = 0;

        // when - insert multibyte chars
        for c in "좋아".chars() {
            s.insert(cursor, c);
            cursor += c.len_utf8();
        }

        // then
        assert_eq!(s, "좋아");
        assert_eq!(cursor, 6);

        // when - delete both chars
        cursor = delete_char_before(&mut s, cursor);
        assert_eq!(s, "좋");

        cursor = delete_char_before(&mut s, cursor);
        assert_eq!(s, "");
        assert_eq!(cursor, 0);
    }
}
