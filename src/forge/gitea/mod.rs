//! Gitea backend, driven by the `tea` CLI.
//!
//! Serves Gitea and Forgejo (including Codeberg) through the same backend:
//! Forgejo serves a compatible REST v1 API, and `tea` talks to both. Host
//! claiming lives in [`tea::is_gitea_host`].

pub mod models;
pub mod tea;

pub use tea::GiteaTeaBackend;
