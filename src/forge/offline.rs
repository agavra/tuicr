//! The backend `create_forge_backend` hands to unit tests.
//!
//! App code builds a backend from the PR's repository on detached threads, out
//! of reach of the fake a test injected. A real one would use the developer's
//! CLI logins, `GERRIT_URL` or tokens, so every request fails here instead.

use std::path::PathBuf;

use crate::error::{Result, TuicrError};
use crate::forge::remote_comments::RemoteReviewThread;
use crate::forge::traits::{
    CreateReviewRequest, ForgeBackend, GhCreateReviewResponse, PagedPullRequests,
    PullRequestCommit, PullRequestDetails, PullRequestListQuery, PullRequestTarget,
};
use crate::model::FilePatch;

pub(super) struct OfflineBackend {
    pub(super) local_checkout: Option<PathBuf>,
}

fn refuse<T>() -> Result<T> {
    Err(TuicrError::Forge(
        "unit tests never contact a forge".to_string(),
    ))
}

impl ForgeBackend for OfflineBackend {
    fn list_pull_requests(&self, _: PullRequestListQuery) -> Result<PagedPullRequests> {
        refuse()
    }
    fn get_pull_request(&self, _: PullRequestTarget) -> Result<PullRequestDetails> {
        refuse()
    }
    fn get_pull_request_diff(&self, _: &PullRequestDetails) -> Result<Vec<FilePatch>> {
        refuse()
    }
    fn list_review_threads(&self, _: &PullRequestDetails) -> Result<Vec<RemoteReviewThread>> {
        refuse()
    }
    fn list_pull_request_commits(&self, _: &PullRequestDetails) -> Result<Vec<PullRequestCommit>> {
        refuse()
    }
    fn get_pull_request_commit_range_diff(
        &self,
        _: &PullRequestDetails,
        _: &str,
        _: &str,
    ) -> Result<Vec<FilePatch>> {
        refuse()
    }
    fn create_review(
        &self,
        _: &PullRequestDetails,
        _: CreateReviewRequest<'_>,
    ) -> Result<GhCreateReviewResponse> {
        refuse()
    }
    fn local_checkout_path(&self) -> Option<PathBuf> {
        self.local_checkout.clone()
    }
    fn is_offline_test_backend(&self) -> bool {
        true
    }
}
