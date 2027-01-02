//! Conservative, marks-only transfer between already loaded review scopes.

use super::{DiffFile, ReviewSession};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AppliedReviewMarks {
    pub files: usize,
    pub hunks: usize,
    pub unverified_diffs: usize,
}

/// Whether imported hunk marks may also complete the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileCompletion {
    ExplicitOnly,
    AllHunksReviewed,
}

/// Reconstruct coverage only when the materialized diff was actually marked.
/// Callers may use a different range boundary to recover an old review: the
/// saved hash, not that reconstruction's expression, is the authority.
pub(crate) fn record_verified_coverage(session: &mut ReviewSession, files: &[DiffFile]) {
    for file in files {
        // An omitted patch is unknown coverage, not a verified empty diff.
        if file.is_unavailable {
            continue;
        }
        if let Some(review) = session.files.get_mut(file.display_path())
            && review.is_diff_reviewed(file.content_hash)
            && !review.reviewed_diff_hunks.contains_key(&file.content_hash)
        {
            review.mark_diff_reviewed(file);
        }
    }
}

/// Add matching marks without copying comments, changing scope, or pruning
/// marks outside `files` (which may be a narrowed commit selection).
pub(crate) fn apply_review_marks(
    source: &ReviewSession,
    destination: &mut ReviewSession,
    files: &[DiffFile],
    completion: FileCompletion,
) -> AppliedReviewMarks {
    let mut applied = AppliedReviewMarks::default();
    for file in files {
        let path = file.display_path();
        let Some(previous) = source.files.get(path) else {
            continue;
        };
        let Some(review) = destination.files.get_mut(path) else {
            continue;
        };
        let whole_diff = previous.is_diff_reviewed(file.content_hash);
        if whole_diff && review.mark_diff_reviewed(file) {
            applied.files += 1;
        }
        if !whole_diff {
            applied.unverified_diffs += previous
                .reviewed_diffs
                .iter()
                .filter(|hash| !previous.reviewed_diff_hunks.contains_key(hash))
                .count();
        }
        let keys = file.hunk_review_keys();
        let before = applied.hunks;
        for key in &keys {
            let covered = previous.reviewed_hunks.contains(key)
                || previous.reviewed_diff_hunks.iter().any(|(hash, coverage)| {
                    previous.is_diff_reviewed(*hash) && coverage.contains(key)
                })
                || whole_diff;
            if covered && review.reviewed_hunks.insert(key.clone()) {
                applied.hunks += 1;
            }
        }
        // Hunkless representations, including unavailable patches, cannot
        // complete a file merely because their empty hunk set is covered.
        // Nor should applying an unrelated source promote old marks.
        if completion == FileCompletion::AllHunksReviewed
            && applied.hunks > before
            && !keys.is_empty()
            && keys.iter().all(|key| review.reviewed_hunks.contains(key))
            && review.mark_diff_reviewed(file)
        {
            applied.files += 1;
        }
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Comment, CommentType, DiffHunk, DiffLine, FileStatus, LineOrigin, SessionDiffSource,
    };
    use std::path::PathBuf;

    fn hunk(start: u32, content: &str) -> DiffHunk {
        DiffHunk {
            header: format!("@@ -{start},1 +{start},1 @@"),
            old_start: start,
            old_count: 1,
            new_start: start,
            new_count: 1,
            lines: vec![DiffLine {
                origin: LineOrigin::Addition,
                content: content.into(),
                old_lineno: None,
                new_lineno: Some(start),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            }],
        }
    }

    fn file(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
        DiffFile {
            old_path: Some(path.into()),
            new_path: Some(path.into()),
            status: FileStatus::Modified,
            content_hash: DiffFile::compute_content_hash(&hunks),
            hunks,
            is_binary: false,
            is_too_large: false,
            is_unavailable: false,
            is_commit_message: false,
        }
    }

    fn session(file: &DiffFile) -> ReviewSession {
        let mut session = ReviewSession::new(
            "/repo".into(),
            "head".into(),
            None,
            SessionDiffSource::CommitRange,
        );
        session.add_diff_file(file);
        session
    }

    fn mark_file(session: &mut ReviewSession, file: &DiffFile) {
        session
            .files
            .get_mut(file.display_path())
            .unwrap()
            .mark_diff_reviewed(file);
    }

    #[test]
    fn should_transfer_explicit_and_whole_file_coverage_but_not_changed_or_new_hunks() {
        let old = file("a.rs", vec![hunk(10, "explicit"), hunk(40, "changed")]);
        let whole = file("b.rs", vec![hunk(10, "first"), hunk(40, "second")]);
        let mut source = session(&old);
        source.add_diff_file(&whole);
        source
            .files
            .get_mut(old.display_path())
            .unwrap()
            .toggle_hunk_reviewed(old.hunk_review_keys()[0].clone());
        mark_file(&mut source, &whole);
        let new = file("a.rs", vec![hunk(20, "explicit"), hunk(50, "edited")]);
        let expanded = file(
            "b.rs",
            vec![hunk(10, "first"), hunk(40, "second"), hunk(70, "new")],
        );
        let mut destination = session(&new);
        destination.add_diff_file(&expanded);

        let applied = apply_review_marks(
            &source,
            &mut destination,
            &[new.clone(), expanded.clone()],
            FileCompletion::ExplicitOnly,
        );
        assert_eq!(
            applied,
            AppliedReviewMarks {
                files: 0,
                hunks: 3,
                unverified_diffs: 0
            }
        );
        assert_eq!(
            destination.files[new.display_path()].reviewed_hunks,
            [new.hunk_review_keys()[0].clone()].into()
        );
        assert_eq!(
            destination.files[expanded.display_path()]
                .reviewed_hunks
                .len(),
            2
        );
        assert!(!destination.files[expanded.display_path()].is_reviewed());
    }

    #[test]
    fn should_preserve_both_reviews_comments_and_identity_and_be_idempotent() {
        let old = file("a.rs", vec![hunk(10, "reviewed")]);
        let new = file("a.rs", vec![hunk(20, "reviewed"), hunk(50, "new")]);
        let unrelated = file("elsewhere.rs", vec![hunk(10, "outside the selection")]);
        let mut source = session(&old);
        mark_file(&mut source, &old);
        source.review_comments.push(Comment::new(
            "source question".into(),
            CommentType::from_id("note"),
            None,
        ));
        source.session_notes = Some("source notes".into());
        let source_before = serde_json::to_value(&source).unwrap();
        let mut destination = session(&new);
        destination.add_diff_file(&unrelated);
        mark_file(&mut destination, &unrelated);
        destination.review_comments.push(Comment::new(
            "destination question".into(),
            CommentType::from_id("note"),
            None,
        ));
        destination.session_notes = Some("destination notes".into());
        let identity = destination.id.clone();

        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                std::slice::from_ref(&new),
                FileCompletion::ExplicitOnly,
            )
            .hunks,
            1
        );
        let after = serde_json::to_value(&destination).unwrap();
        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                &[new],
                FileCompletion::ExplicitOnly,
            ),
            AppliedReviewMarks::default()
        );
        assert_eq!(serde_json::to_value(&destination).unwrap(), after);
        assert_eq!(serde_json::to_value(&source).unwrap(), source_before);
        assert_eq!(destination.id, identity);
        assert_eq!(
            destination.review_comments[0].content,
            "destination question"
        );
        assert_eq!(
            destination.session_notes.as_deref(),
            Some("destination notes")
        );
        assert!(destination.files[unrelated.display_path()].is_reviewed());
    }

    #[test]
    fn should_not_match_split_merged_duplicate_or_different_path_hunks() {
        let old = file("a.rs", vec![hunk(10, "same"), hunk(40, "same")]);
        let mut source = session(&old);
        mark_file(&mut source, &old);
        let candidates = [
            file("a.rs", vec![hunk(20, "same"), hunk(50, "same")]),
            file("a.rs", vec![hunk(10, "same")]),
            file("renamed.rs", vec![hunk(10, "same"), hunk(40, "same")]),
            file("a.rs", vec![hunk(10, "merged")]),
        ];
        for mut new in candidates {
            // Whole-diff identity is independently valid. Exercise only hunk
            // transfer here, not an exact whole-diff match.
            new.content_hash = old.content_hash.wrapping_add(1);
            let mut destination = session(&new);
            assert_eq!(
                apply_review_marks(
                    &source,
                    &mut destination,
                    &[new],
                    FileCompletion::AllHunksReviewed,
                ),
                AppliedReviewMarks::default()
            );
        }
        let unique = file("a.rs", vec![hunk(10, "same")]);
        let mut source = session(&unique);
        mark_file(&mut source, &unique);
        let repeated = file("a.rs", vec![hunk(10, "same"), hunk(40, "same")]);
        let mut destination = session(&repeated);
        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                &[repeated],
                FileCompletion::AllHunksReviewed,
            ),
            AppliedReviewMarks::default()
        );
    }

    #[test]
    fn should_complete_files_only_when_requested_and_never_infer_empty_hunk_coverage() {
        let old = file("a.rs", vec![hunk(10, "first"), hunk(40, "second")]);
        let mut source = session(&old);
        source
            .files
            .get_mut(old.display_path())
            .unwrap()
            .reviewed_hunks
            .extend(old.hunk_review_keys());
        for (completion, complete) in [
            (FileCompletion::ExplicitOnly, false),
            (FileCompletion::AllHunksReviewed, true),
        ] {
            let mut destination = session(&old);
            let applied = apply_review_marks(
                &source,
                &mut destination,
                std::slice::from_ref(&old),
                completion,
            );
            assert_eq!(applied.files, usize::from(complete));
            assert_eq!(applied.hunks, 2);
            assert_eq!(
                destination.files[old.display_path()].is_reviewed(),
                complete
            );
            assert_eq!(
                destination.files[old.display_path()].reviewed_hunks,
                old.hunk_review_keys().into_iter().collect(),
            );
            if complete {
                assert_eq!(
                    destination.files[old.display_path()].reviewed_diff_hunks[&old.content_hash]
                        .len(),
                    2
                );
            } else {
                let review = &destination.files[old.display_path()];
                assert!(review.reviewed_diffs.is_empty());
                assert!(review.reviewed_diff_hunks.is_empty());
            }
        }
        for (binary, too_large, unavailable) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
            (false, false, false),
        ] {
            let mut old = file("a.rs", vec![]);
            old.is_binary = binary;
            old.is_too_large = too_large;
            old.is_unavailable = unavailable;
            old.content_hash = 10;
            let mut source = session(&old);
            mark_file(&mut source, &old);
            let mut changed = old.clone();
            changed.content_hash = 20;
            let mut destination = session(&changed);
            assert_eq!(
                apply_review_marks(
                    &source,
                    &mut destination,
                    &[changed],
                    FileCompletion::AllHunksReviewed,
                ),
                AppliedReviewMarks::default()
            );
            let mut destination = session(&old);
            assert_eq!(
                apply_review_marks(
                    &source,
                    &mut destination,
                    &[old],
                    FileCompletion::AllHunksReviewed,
                ),
                AppliedReviewMarks {
                    files: 1,
                    ..AppliedReviewMarks::default()
                }
            );
        }
    }

    #[test]
    fn should_not_certify_unavailable_reconstructions_as_empty_coverage() {
        let available = file("a.rs", vec![hunk(10, "reviewed")]);
        let unavailable = DiffFile {
            hunks: Vec::new(),
            is_unavailable: true,
            ..available.clone()
        };
        let mut source = session(&available);
        source
            .files
            .get_mut(available.display_path())
            .unwrap()
            .toggle_diff_reviewed(available.content_hash);
        let before = serde_json::to_value(&source).unwrap();

        // Even a matching saved hash cannot certify an omitted patch.
        record_verified_coverage(&mut source, &[unavailable]);
        assert_eq!(
            serde_json::to_value(&source).unwrap(),
            before,
            "an unavailable reconstruction must leave hunk coverage unknown"
        );

        record_verified_coverage(&mut source, std::slice::from_ref(&available));
        let review = &source.files[available.display_path()];
        assert!(review.is_diff_reviewed(available.content_hash));
        assert_eq!(
            review.reviewed_diff_hunks[&available.content_hash],
            available.hunk_review_keys().into_iter().collect()
        );
    }

    #[test]
    fn should_only_reconstruct_coverage_for_matching_active_hashes() {
        let old = file("a.rs", vec![hunk(10, "first")]);
        let mut source = session(&old);
        source
            .files
            .get_mut(old.display_path())
            .unwrap()
            .toggle_diff_reviewed(old.content_hash);
        let changed = file("a.rs", vec![hunk(10, "first"), hunk(40, "new")]);
        record_verified_coverage(&mut source, std::slice::from_ref(&changed));
        assert!(
            source.files[old.display_path()]
                .reviewed_diff_hunks
                .is_empty()
        );
        let mut destination = session(&changed);
        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                std::slice::from_ref(&changed),
                FileCompletion::ExplicitOnly,
            ),
            AppliedReviewMarks {
                unverified_diffs: 1,
                ..AppliedReviewMarks::default()
            }
        );

        record_verified_coverage(&mut source, std::slice::from_ref(&old));
        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                &[changed],
                FileCompletion::ExplicitOnly,
            ),
            AppliedReviewMarks {
                hunks: 1,
                ..AppliedReviewMarks::default()
            }
        );
        source
            .files
            .get_mut(old.display_path())
            .unwrap()
            .toggle_diff_reviewed(old.content_hash);
        record_verified_coverage(&mut source, &[old]);
        assert!(
            source.files[&PathBuf::from("a.rs")]
                .reviewed_diff_hunks
                .is_empty()
        );
    }

    #[test]
    fn should_combine_sources_without_copying_unrelated_file_or_diff_entries() {
        let first = file("a.rs", vec![hunk(10, "first")]);
        let second = file("a.rs", vec![hunk(40, "second")]);
        let combined = file(
            "a.rs",
            vec![hunk(10, "first"), hunk(40, "second"), hunk(70, "new")],
        );
        let mut source = session(&first);
        mark_file(&mut source, &first);
        source.add_diff_file(&file(
            "source-only.rs",
            vec![hunk(10, "not in destination")],
        ));
        let mut other = session(&second);
        mark_file(&mut other, &second);
        let mut destination = session(&combined);

        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                std::slice::from_ref(&combined),
                FileCompletion::ExplicitOnly,
            )
            .hunks,
            1
        );
        assert_eq!(
            apply_review_marks(
                &other,
                &mut destination,
                &[combined],
                FileCompletion::ExplicitOnly,
            )
            .hunks,
            1
        );
        let review = &destination.files[first.display_path()];
        assert_eq!(review.reviewed_hunks.len(), 2);
        assert!(review.reviewed_diffs.is_empty());
        assert_eq!(destination.files.len(), 1);
    }

    #[test]
    fn should_ignore_coverage_for_an_unmarked_diff_and_changed_context() {
        let old = file("a.rs", vec![hunk(10, "same")]);
        let mut source = session(&old);
        mark_file(&mut source, &old);
        source
            .files
            .get_mut(old.display_path())
            .unwrap()
            .reviewed_diffs
            .clear();
        let expanded = file("a.rs", vec![hunk(10, "same"), hunk(40, "new")]);
        let mut destination = session(&expanded);
        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                &[expanded],
                FileCompletion::ExplicitOnly,
            ),
            AppliedReviewMarks::default()
        );

        let mut source = session(&old);
        source
            .files
            .get_mut(old.display_path())
            .unwrap()
            .toggle_hunk_reviewed(old.hunk_review_keys()[0].clone());
        let mut contextual = old.clone();
        contextual.hunks[0].lines.insert(
            0,
            DiffLine {
                origin: LineOrigin::Context,
                content: "changed adjacent context".into(),
                old_lineno: Some(9),
                new_lineno: Some(9),
                raw_content: None,
                highlighted_spans: None,
                stage: None,
            },
        );
        contextual.content_hash = DiffFile::compute_content_hash(&contextual.hunks);
        let mut destination = session(&contextual);
        assert_eq!(
            apply_review_marks(
                &source,
                &mut destination,
                &[contextual],
                FileCompletion::ExplicitOnly,
            ),
            AppliedReviewMarks::default()
        );
    }
}
