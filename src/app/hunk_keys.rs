//! Cache of per-file hunk review keys.
//!
//! Every key depends on all of a file's hunks, so working one out hashes the
//! whole file, and the renderers ask once per hunk.
//!
//! Entries are validated on lookup instead of invalidated where `diff_files`
//! changes: it is replaced, sorted and shifted in many places, and a missed one
//! would put a reviewed mark on the wrong hunk. Coloring leaves entries valid.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::model::DiffFile;

#[derive(Default)]
pub(in crate::app) struct HunkKeyCache(RefCell<HashMap<PathBuf, Entry>>);

struct Entry {
    content_hash: u64,
    hunks_ptr: usize,
    hunks_len: usize,
    keys: Arc<[String]>,
}

impl HunkKeyCache {
    /// `file.hunk_review_keys()`, computed once per parsed `DiffFile` buffer.
    ///
    /// Validated in O(1) using `content_hash` plus the `hunks` Vec pointer and
    /// length: replacing or reloading `diff_files` allocates a new `Vec`, while
    /// in-place syntax/word-diff coloring only mutates `DiffLine` fields inside
    /// the existing buffer and leaves the entry warm.
    pub(in crate::app) fn keys(&self, file: &DiffFile) -> Arc<[String]> {
        let hunks_ptr = file.hunks.as_ptr() as usize;
        let hunks_len = file.hunks.len();
        if let Some(entry) = self.0.borrow().get(file.display_path())
            && entry.content_hash == file.content_hash
            && entry.hunks_ptr == hunks_ptr
            && entry.hunks_len == hunks_len
        {
            return Arc::clone(&entry.keys);
        }
        let keys: Arc<[String]> = file.hunk_review_keys().into();
        self.0.borrow_mut().insert(
            file.display_path().clone(),
            Entry {
                content_hash: file.content_hash,
                hunks_ptr,
                hunks_len,
                keys: Arc::clone(&keys),
            },
        );
        keys
    }

    pub(in crate::app) fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::render_perf_tests::{app_with, file};

    /// A file with two hunks of identical content, so both get line-aware keys.
    fn two_hunk_file() -> DiffFile {
        let mut file = file("src/a.rs", 5);
        let mut second = file.hunks[0].clone();
        second.old_start = 500;
        second.new_start = 500;
        file.hunks.push(second);
        rehash(&mut file);
        file
    }

    fn rehash(file: &mut DiffFile) {
        file.content_hash = DiffFile::compute_content_hash(&file.hunks);
    }

    #[test]
    fn should_match_uncached_keys_as_the_file_changes() {
        let cache = HunkKeyCache::default();
        let mut file = two_hunk_file();
        let assert_fresh = |file: &DiffFile| {
            assert_eq!(*cache.keys(file), *file.hunk_review_keys());
        };
        assert_fresh(&file);

        // Freshly parsed replacement with same content but shifted line numbers.
        let mut shifted = file.clone();
        shifted.hunks[1].new_start += 1;
        assert_fresh(&shifted);

        // Same layout, different content.
        file.hunks[1].lines[0].content = "changed".to_string();
        rehash(&mut file);
        assert_fresh(&file);

        // Same content, different hunk count.
        file.hunks.pop();
        rehash(&mut file);
        assert_fresh(&file);

        file.hunks.clear();
        rehash(&mut file);
        assert_fresh(&file);

        // Explicit clear drops cached entries.
        let cached = cache.keys(&shifted);
        assert!(Arc::ptr_eq(&cached, &cache.keys(&shifted)));
        cache.clear();
        assert!(!Arc::ptr_eq(&cached, &cache.keys(&shifted)));
        assert_fresh(&shifted);
    }

    #[test]
    fn should_keep_the_cached_keys_when_scrolling_colors_another_hunk() {
        let mut file = two_hunk_file();
        for line in &mut file.hunks[1].lines {
            line.highlighted_spans = None;
        }
        let mut app = app_with(vec![file]);
        app.session.add_diff_file(&app.diff_files[0]);
        let key = app.diff_files[0].hunk_review_keys()[0].clone();
        app.session
            .get_file_mut(app.diff_files[0].display_path())
            .unwrap()
            .reviewed_hunks
            .insert(key);
        app.rebuild_annotations();
        assert!(app.is_hunk_reviewed(0, 0));
        let warm = app.hunk_keys.keys(&app.diff_files[0]);

        app.diff_state.scroll_offset = app.line_annotations.len() - 1;
        app.color_visible_hunks(1);

        assert!(
            app.diff_files[0].hunks[1].lines[0]
                .highlighted_spans
                .is_some(),
            "the newly visited hunk was not colored"
        );
        assert!(Arc::ptr_eq(&warm, &app.hunk_keys.keys(&app.diff_files[0])));
        assert!(app.is_hunk_reviewed(0, 0));
    }
}
