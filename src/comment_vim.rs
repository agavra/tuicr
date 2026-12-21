//! Vim-style modal editing for the comment box, backed by `edtui`.
//!
//! An overlay: `App::comment_buffer`/`comment_cursor` stay canonical (rendering
//! reads them); the editor syncs back into them after each event. Cursor
//! conversions bridge tuicr's UTF-8 byte offset and edtui's `Index2` (row +
//! char-col), both UTF-8 aware.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use edtui::actions::{DeleteChar, Execute, InsertChar, LineBreak};
use edtui::{EditorEventHandler, EditorMode, EditorState, Index2, Lines};

/// Key codes edtui can convert; anything else makes it panic.
fn edtui_handles(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Char(_)
            | KeyCode::Enter
            | KeyCode::Esc
            | KeyCode::Backspace
            | KeyCode::Delete
            | KeyCode::Tab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
    )
}

/// Active modal editor for the comment box. Present only while in comment mode
/// with `comment_vim` enabled.
pub struct CommentVimEditor {
    state: EditorState,
    events: EditorEventHandler,
}

impl CommentVimEditor {
    /// Build an editor seeded from the buffer text + byte cursor, starting in
    /// Insert mode (typing works immediately; `Esc` drops to Normal).
    pub fn from_buffer(text: &str, cursor_byte: usize) -> Self {
        let mut state = EditorState::new(Lines::from(text));
        state.mode = EditorMode::Insert;
        state.cursor = byte_to_index2(text, cursor_byte);
        Self {
            state,
            events: EditorEventHandler::default(),
        }
    }

    /// True when the editor is in Normal mode. Used to decide whether `Esc`
    /// cancels the comment and whether `Enter` submits.
    pub fn is_normal_mode(&self) -> bool {
        self.state.mode == EditorMode::Normal
    }

    /// Short status label for the current mode. The catch-all tolerates any
    /// extra edtui modes (e.g. search).
    pub fn label(&self) -> &'static str {
        match self.state.mode {
            EditorMode::Normal => "NORMAL",
            EditorMode::Insert => "INSERT",
            EditorMode::Visual => "VISUAL",
            _ => "NORMAL",
        }
    }

    /// Feed a key event to the editor and return the resulting
    /// `(text, byte_cursor)` for the caller to sync into the canonical buffer.
    pub fn feed_key(&mut self, key: KeyEvent) -> (String, usize) {
        // edtui panics on keys it cannot map (BackTab, F-keys, Insert, ...), so
        // only forward the ones it understands. Normal-mode comment type
        // cycling is handled by the caller.
        // edtui's vim keymap has no Insert-mode `^W` (only its emacs keymap does),
        // and its word-delete overshoots at column 0, so handle it here.
        if self.state.mode == EditorMode::Insert
            && key.code == KeyCode::Char('w')
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            self.delete_word_backward();
        } else if edtui_handles(key.code) {
            self.events.on_key_event(key, &mut self.state);
        }
        self.text_and_cursor()
    }

    /// Vim's Insert-mode `^W`: delete the whitespace and then the run of
    /// same-class characters (word vs punctuation) before the cursor. At the
    /// start of a line it joins with the previous line, like Backspace.
    fn delete_word_backward(&mut self) {
        let (text, cursor) = self.text_and_cursor();
        if cursor == 0 {
            return;
        }
        let before = &text[..cursor];
        let class = |c: char| {
            if c.is_whitespace() {
                0
            } else if c.is_alphanumeric() || c == '_' {
                1
            } else {
                2
            }
        };
        let mut start = cursor;
        let mut chars = before.char_indices().rev().peekable();
        if let Some(&(_, '\n')) = chars.peek() {
            start = cursor - 1;
        } else {
            while let Some(&(i, c)) = chars.peek() {
                if c == '\n' || class(c) != 0 {
                    break;
                }
                start = i;
                chars.next();
            }
            if let Some(&(_, c)) = chars.peek() {
                let k = class(c);
                if c != '\n' && k != 0 {
                    while let Some(&(i, c)) = chars.peek() {
                        if class(c) != k || c == '\n' {
                            break;
                        }
                        start = i;
                        chars.next();
                    }
                }
            }
        }
        // Delete the whole range as one undoable edit.
        DeleteChar(text[start..cursor].chars().count()).execute(&mut self.state);
    }

    /// Feed a bracketed-paste payload, returning the synced `(text, byte_cursor)`.
    pub fn feed_paste(&mut self, text: String) -> (String, usize) {
        if self.state.mode == EditorMode::Insert {
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            if !text.is_empty() {
                // edtui's Paste action appends after the cursor (Normal-mode `p`)
                // even in Insert mode; insert at the cursor like typed text.
                // A zero-count DeleteChar captures one undo step and deletes nothing.
                DeleteChar(0).execute(&mut self.state);
                for ch in text.chars() {
                    if ch == '\n' {
                        LineBreak(1).execute(&mut self.state);
                    } else {
                        InsertChar(ch).execute(&mut self.state);
                    }
                }
            }
        } else {
            self.events.on_event(Event::Paste(text), &mut self.state);
        }
        self.text_and_cursor()
    }

    /// Extract the full buffer text and the byte-offset cursor.
    pub fn text_and_cursor(&self) -> (String, usize) {
        let text = self.state.lines.to_string();
        let cursor = index2_to_byte(&text, self.state.cursor);
        (text, cursor)
    }
}

/// Convert an edtui `(row, col)` index into a UTF-8 byte offset into `text`.
/// `col` counts characters within the row; values past the end of a line clamp
/// to the line end, and rows past the end clamp to the buffer end.
pub fn index2_to_byte(text: &str, idx: Index2) -> usize {
    let mut offset = 0usize;
    for (row, line) in text.split('\n').enumerate() {
        if row == idx.row {
            // Walk `col` characters into this line.
            for (chars, (byte, _)) in line.char_indices().enumerate() {
                if chars == idx.col {
                    return offset + byte;
                }
            }
            // col at or beyond the last char: clamp to end of line.
            return offset + line.len();
        }
        offset += line.len() + 1; // + 1 for the '\n' separator
    }
    text.len()
}

/// Convert a UTF-8 byte offset into an edtui `(row, col)` index, where `col` is
/// a character index within the row.
pub fn byte_to_index2(text: &str, byte: usize) -> Index2 {
    let byte = byte.min(text.len());
    let mut row = 0usize;
    let mut line_start = 0usize;
    for (i, ch) in text.char_indices() {
        if i >= byte {
            break;
        }
        if ch == '\n' {
            row += 1;
            line_start = i + 1;
        }
    }
    let col = text[line_start..byte].chars().count();
    Index2::new(row, col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn special(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn insert_mode_typing_syncs_buffer() {
        let mut editor = CommentVimEditor::from_buffer("", 0);
        assert!(!editor.is_normal_mode());
        let mut last = (String::new(), 0);
        for c in "hi".chars() {
            last = editor.feed_key(key(c));
        }
        assert_eq!(last, ("hi".to_string(), 2));
        assert_eq!(editor.label(), "INSERT");
    }

    #[test]
    fn insert_mode_backtab_is_ignored() {
        let mut editor = CommentVimEditor::from_buffer("hello", 5);
        let result = editor.feed_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(result, ("hello".to_string(), 5));
        assert_eq!(editor.label(), "INSERT");
        assert_eq!(editor.feed_key(key('!')), ("hello!".to_string(), 6));
    }

    #[test]
    fn unmapped_keys_are_ignored_in_both_modes() {
        let mut editor = CommentVimEditor::from_buffer("hello", 5);
        for code in [KeyCode::F(1), KeyCode::Insert] {
            let r = editor.feed_key(KeyEvent::new(code, KeyModifiers::NONE));
            assert_eq!(r, ("hello".to_string(), 5));
        }
        editor.feed_key(special(KeyCode::Esc));
        assert_eq!(editor.label(), "NORMAL");
        let r = editor.feed_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
        assert_eq!(r.0, "hello");
    }

    #[test]
    fn insert_mode_ctrl_w_deletes_previous_word() {
        let mut editor = CommentVimEditor::from_buffer("hello world", 11);
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(editor.feed_key(ctrl_w), ("hello ".to_string(), 6));
        assert_eq!(editor.label(), "INSERT");
    }

    #[test]
    fn one_undo_restores_the_ctrl_w_deletion() {
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        for (original, cursor, expected) in [
            ("keepme éclair", "keepme éclair".len(), ("keepme ", 7)),
            ("first\nsecond", "first\n".len(), ("firstsecond", 5)),
        ] {
            let mut editor = CommentVimEditor::from_buffer(original, cursor);
            assert_eq!(
                editor.feed_key(ctrl_w),
                (expected.0.to_string(), expected.1)
            );
            editor.feed_key(special(KeyCode::Esc));
            assert_eq!(editor.feed_key(key('u')).0, original);
        }
    }

    fn paste_at(text: &str, cursor: usize, pasted: &str) -> (String, usize) {
        CommentVimEditor::from_buffer(text, cursor).feed_paste(pasted.to_string())
    }

    #[test]
    fn insert_mode_paste_inserts_at_the_cursor() {
        assert_eq!(paste_at("ab", 0, "XY"), ("XYab".to_string(), 2));
        assert_eq!(paste_at("ab", 1, "XY"), ("aXYb".to_string(), 3));
        assert_eq!(paste_at("ab", 2, "XY"), ("abXY".to_string(), 4));
        assert_eq!(paste_at("", 0, "XY"), ("XY".to_string(), 2));
        assert_eq!(
            paste_at("hello world", 5, "XY"),
            ("helloXY world".to_string(), 7)
        );
        assert_eq!(
            paste_at("héllo", "hé".len(), "✓"),
            ("hé✓llo".to_string(), "hé✓".len())
        );
        assert_eq!(paste_at("ab", 1, ""), ("ab".to_string(), 1));
    }

    #[test]
    fn insert_mode_paste_after_typing_appends_at_the_cursor() {
        let mut editor = CommentVimEditor::from_buffer("", 0);
        for c in "typed ".chars() {
            editor.feed_key(key(c));
        }
        assert_eq!(
            editor.feed_paste("PASTED".to_string()),
            ("typed PASTED".to_string(), 12)
        );
        assert_eq!(editor.feed_key(key('!')).0, "typed PASTED!");
    }

    #[test]
    fn insert_mode_paste_normalizes_newlines() {
        assert_eq!(paste_at("abc", 1, "X\r\nY"), ("aX\nYbc".to_string(), 4));
        assert_eq!(paste_at("abc", 1, "X\rY"), ("aX\nYbc".to_string(), 4));
        assert_eq!(
            paste_at("line1\nline2", 5, "A\nB"),
            ("line1A\nB\nline2".to_string(), 8)
        );
        assert_eq!(paste_at("ab", 1, "\nX"), ("a\nXb".to_string(), 3));
        assert_eq!(paste_at("ab", 2, "X\r\nY"), ("abX\nY".to_string(), 5));
    }

    #[test]
    fn one_undo_restores_the_pre_paste_text() {
        for (original, cursor, pasted, after_paste) in [
            ("abc", 1, "XY", ("aXYbc", 3)),
            ("ab\ncd", 1, "X\r\nY", ("aX\nYb\ncd", 4)),
        ] {
            let mut editor = CommentVimEditor::from_buffer(original, cursor);
            assert_eq!(
                editor.feed_paste(pasted.to_string()),
                (after_paste.0.to_string(), after_paste.1)
            );
            editor.feed_key(special(KeyCode::Esc));
            assert_eq!(editor.feed_key(key('u')).0, original);
        }
    }

    #[test]
    fn normal_and_visual_mode_paste_is_unchanged() {
        let mut editor = CommentVimEditor::from_buffer("ab", 0);
        editor.feed_key(special(KeyCode::Esc));
        assert_eq!(editor.feed_paste("XY".to_string()), ("aXYb".to_string(), 2));

        let mut editor = CommentVimEditor::from_buffer("abc", 0);
        editor.feed_key(special(KeyCode::Esc));
        editor.feed_key(key('v'));
        editor.feed_key(key('l'));
        assert_eq!(editor.feed_paste("XY".to_string()).0, "XYc");
    }

    #[test]
    fn insert_mode_ctrl_w_stops_at_punctuation() {
        let mut editor = CommentVimEditor::from_buffer(".word", 5);
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(editor.feed_key(ctrl_w), (".".to_string(), 1));
    }

    #[test]
    fn insert_mode_ctrl_w_mid_word_deletes_up_to_cursor() {
        let mut editor = CommentVimEditor::from_buffer("hello world", 9);
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(editor.feed_key(ctrl_w), ("hello ld".to_string(), 6));
    }

    #[test]
    fn insert_mode_ctrl_w_skips_trailing_whitespace() {
        let mut editor = CommentVimEditor::from_buffer("hello world   ", 14);
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(editor.feed_key(ctrl_w), ("hello ".to_string(), 6));
    }

    #[test]
    fn insert_mode_ctrl_w_at_word_start_deletes_previous_word_and_space() {
        let mut editor = CommentVimEditor::from_buffer("hello world", 6);
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(editor.feed_key(ctrl_w), ("world".to_string(), 0));
    }

    #[test]
    fn esc_switches_to_normal_mode() {
        let mut editor = CommentVimEditor::from_buffer("hello", 5);
        editor.feed_key(special(KeyCode::Esc));
        assert!(editor.is_normal_mode());
        assert_eq!(editor.label(), "NORMAL");
    }

    #[test]
    fn normal_mode_x_deletes_char_under_cursor() {
        // Seed "abc" with cursor at start, drop to normal, delete first char.
        let mut editor = CommentVimEditor::from_buffer("abc", 0);
        editor.feed_key(special(KeyCode::Esc));
        let (text, _) = editor.feed_key(key('x'));
        assert_eq!(text, "bc");
    }

    #[test]
    fn normal_mode_dd_deletes_line() {
        let mut editor = CommentVimEditor::from_buffer("line1\nline2", 0);
        editor.feed_key(special(KeyCode::Esc));
        editor.feed_key(key('d'));
        let (text, _) = editor.feed_key(key('d'));
        assert_eq!(text, "line2");
    }

    fn roundtrip(text: &str, byte: usize) {
        let idx = byte_to_index2(text, byte);
        assert_eq!(
            index2_to_byte(text, idx),
            byte,
            "roundtrip failed for {text:?} @ {byte}"
        );
    }

    #[test]
    fn roundtrip_ascii_multiline() {
        let text = "hello\nworld\nfoo";
        for byte in 0..=text.len() {
            if text.is_char_boundary(byte) {
                roundtrip(text, byte);
            }
        }
    }

    #[test]
    fn roundtrip_multibyte() {
        // CJK + emoji across lines.
        let text = "héllo\n世界\n👋🏽 bye";
        for byte in 0..=text.len() {
            if text.is_char_boundary(byte) {
                roundtrip(text, byte);
            }
        }
    }

    #[test]
    fn index2_clamps_past_line_and_buffer() {
        let text = "ab\ncd";
        // col past end of row 0 clamps to end of "ab" (byte 2).
        assert_eq!(index2_to_byte(text, Index2::new(0, 99)), 2);
        // row past end clamps to buffer end.
        assert_eq!(index2_to_byte(text, Index2::new(99, 0)), text.len());
    }

    #[test]
    fn byte_to_index2_on_second_line() {
        let text = "ab\ncde";
        // byte 4 = 'd' on row 1, col 1.
        let idx = byte_to_index2(text, 4);
        assert_eq!((idx.row, idx.col), (1, 1));
    }
}
