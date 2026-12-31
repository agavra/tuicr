mod archive;
mod executable_swap;
mod installation;
mod source;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use ureq::Agent;

use self::archive::extract_binary;
use self::executable_swap::swap_executable;
use self::installation::{
    detect_external_manager, detect_install_method, manager_command, state_home,
};
use self::source::{release_api_url, release_asset_name, release_asset_url};
use super::check::{USER_AGENT, is_newer_version};

pub use self::installation::InstallMethod;

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
// Release archives can outgrow ureq's 10 MiB default body limit. Keep an
// explicit bound on both compressed archives and release metadata.
const MAX_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    ManagerCompleted(InstallMethod),
    Updated {
        method: InstallMethod,
        previous_version: String,
        new_version: String,
    },
    UpToDate {
        method: InstallMethod,
        version: String,
    },
}

impl fmt::Display for UpdateOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ManagerCompleted(method) => write!(f, "Update completed through {method}."),
            Self::Updated {
                method,
                previous_version,
                new_version,
            } => write!(
                f,
                "Updated tuicr from {previous_version} to {new_version} ({method})."
            ),
            Self::UpToDate { method, version } => {
                write!(f, "tuicr {version} is already up to date ({method}).")
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("could not locate the running tuicr executable: {0}")]
    CurrentExecutable(#[source] std::io::Error),
    #[error("failed to fetch update metadata: {0}")]
    Network(String),
    #[error("invalid GitHub release metadata: {0}")]
    ReleaseMetadata(String),
    #[error("tuicr does not publish pre-built binaries for {arch}-{os}")]
    UnsupportedPlatform { os: String, arch: String },
    #[error("release asset '{0}' was not found")]
    MissingAsset(String),
    #[error("release asset '{0}' has no SHA-256 digest; refusing an unverified update")]
    MissingDigest(String),
    #[error("SHA-256 verification failed for '{0}'")]
    Integrity(String),
    #[error("failed to extract '{asset}': {detail}")]
    Archive { asset: String, detail: String },
    #[error("{method} manages this tuicr installation; update it with {hint}")]
    ExternallyManaged {
        method: InstallMethod,
        hint: &'static str,
    },
    #[error("{0} cannot install a specific tuicr version; use that manager's pinning workflow")]
    VersionPinUnsupported(InstallMethod),
    #[error("{method} could not update tuicr: {detail}")]
    Manager {
        method: InstallMethod,
        detail: String,
    },
    #[error("could not replace '{path}': {detail}")]
    Replace { path: PathBuf, detail: String },
}

pub fn update_installed() -> Result<UpdateOutcome, UpdateError> {
    update_with_runtime(&SystemRuntime, UpdateContext::current()?)
}

pub fn update_to_version(version: &Version) -> Result<UpdateOutcome, UpdateError> {
    update_version_with_runtime(&SystemRuntime, UpdateContext::current()?, version)
}

#[derive(Debug)]
struct UpdateContext {
    executable: PathBuf,
    method: InstallMethod,
    current_version: String,
    os: String,
    arch: String,
    target_env: String,
}

impl UpdateContext {
    fn current() -> Result<Self, UpdateError> {
        let executable = std::env::current_exe().map_err(UpdateError::CurrentExecutable)?;
        let home = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
        let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
        Self::resolve(&executable, home.as_deref(), cargo_home.as_deref())
    }

    /// Canonicalizes the executable and Cargo root alike, then detects the install method.
    fn resolve(
        executable: &Path,
        home: Option<&Path>,
        cargo_home: Option<&Path>,
    ) -> Result<Self, UpdateError> {
        let executable = canonical_executable(executable)?;
        let cargo_root = canonical_cargo_root(home, cargo_home);
        let user = std::env::var("USER").ok().or_else(|| {
            home.and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
        });
        let state_home = state_home(std::env::var_os("XDG_STATE_HOME").as_deref(), home);
        let method = detect_external_manager(
            &executable,
            state_home.as_deref(),
            user.as_deref(),
            Path::new("/"),
        )
        .unwrap_or_else(|| detect_install_method(&executable, None, cargo_root.as_deref()));

        Ok(Self {
            executable,
            method,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            target_env: if cfg!(target_env = "musl") {
                "musl".to_string()
            } else if cfg!(target_env = "gnu") {
                "gnu".to_string()
            } else {
                String::new()
            },
        })
    }
}

fn canonical_executable(executable: &Path) -> Result<PathBuf, UpdateError> {
    std::fs::canonicalize(executable).map_err(UpdateError::CurrentExecutable)
}

/// The Cargo root, canonicalized like the executable so symlinked homes
/// (macOS `/var`, `/home` -> `/usr/home`) and Windows `\\?\` paths compare equal.
fn canonical_cargo_root(home: Option<&Path>, cargo_home: Option<&Path>) -> Option<PathBuf> {
    let root = cargo_home
        .map(Path::to_path_buf)
        .or_else(|| home.map(|path| path.join(".cargo")))?;
    Some(std::fs::canonicalize(&root).unwrap_or(root))
}

trait UpdateRuntime {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, UpdateError>;
    fn run_command(
        &self,
        method: InstallMethod,
        program: &str,
        args: &[&str],
    ) -> Result<(), UpdateError>;
    fn replace_executable(&self, path: &Path, contents: &[u8]) -> Result<(), UpdateError>;
    fn warn(&self, message: &str);
}

struct SystemRuntime;

impl UpdateRuntime for SystemRuntime {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let config = Agent::config_builder()
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .build();
        let agent: Agent = config.into();
        agent
            .get(url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|error| UpdateError::Network(error.to_string()))?
            .into_body()
            .with_config()
            .limit(MAX_DOWNLOAD_BYTES)
            .read_to_vec()
            .map_err(|error| UpdateError::Network(error.to_string()))
    }

    fn run_command(
        &self,
        method: InstallMethod,
        program: &str,
        args: &[&str],
    ) -> Result<(), UpdateError> {
        let rendered = display_command(program, args);
        let status =
            Command::new(program)
                .args(args)
                .status()
                .map_err(|error| UpdateError::Manager {
                    method,
                    detail: format!("failed to run `{rendered}`: {error}"),
                })?;
        status.success().then_some(()).ok_or(UpdateError::Manager {
            method,
            detail: format!("`{rendered}` exited with {status}"),
        })
    }

    fn replace_executable(&self, path: &Path, contents: &[u8]) -> Result<(), UpdateError> {
        swap_executable(path, contents)
    }

    fn warn(&self, message: &str) {
        eprintln!("{message}");
    }
}

fn update_with_runtime(
    runtime: &impl UpdateRuntime,
    context: UpdateContext,
) -> Result<UpdateOutcome, UpdateError> {
    update_with_optional_version(runtime, context, None)
}

fn update_version_with_runtime(
    runtime: &impl UpdateRuntime,
    context: UpdateContext,
    version: &Version,
) -> Result<UpdateOutcome, UpdateError> {
    update_with_optional_version(runtime, context, Some(version))
}

fn update_with_optional_version(
    runtime: &impl UpdateRuntime,
    context: UpdateContext,
    version: Option<&Version>,
) -> Result<UpdateOutcome, UpdateError> {
    let method = context.method;
    if let Some(hint) = method.external_update_hint() {
        return Err(UpdateError::ExternallyManaged { method, hint });
    }
    if let Some(version) = version {
        return match method {
            InstallMethod::Cargo => {
                let version = version.to_string();
                runtime.run_command(
                    method,
                    "cargo",
                    &["install", "tuicr", "--version", &version, "--force"],
                )?;
                Ok(UpdateOutcome::ManagerCompleted(method))
            }
            InstallMethod::Direct => update_direct(runtime, &context, method, Some(version)),
            _ => Err(UpdateError::VersionPinUnsupported(method)),
        };
    }
    if let Some(command) = manager_command(method, &context.executable) {
        if let Some(warning) = command.warning {
            runtime.warn(warning);
        }
        let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
        runtime.run_command(method, command.program, &args)?;
        return Ok(UpdateOutcome::ManagerCompleted(method));
    }
    update_direct(runtime, &context, method, None)
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    // GitHub computes SHA-256 digests when release assets are uploaded:
    // https://github.blog/changelog/2025-06-03-releases-now-expose-digests-for-release-assets/
    // Keep this optional so missing data fails closed instead of breaking deserialization.
    digest: Option<String>,
}

fn update_direct(
    runtime: &impl UpdateRuntime,
    context: &UpdateContext,
    method: InstallMethod,
    requested_version: Option<&Version>,
) -> Result<UpdateOutcome, UpdateError> {
    let metadata = runtime.fetch(&release_api_url(requested_version))?;
    let release: GitHubRelease = serde_json::from_slice(&metadata)
        .map_err(|error| UpdateError::ReleaseMetadata(error.to_string()))?;
    let release_version = Version::parse(release.tag_name.trim_start_matches('v'))
        .map_err(|error| UpdateError::ReleaseMetadata(error.to_string()))?;
    if let Some(requested) = requested_version.filter(|requested| *requested != &release_version) {
        return Err(UpdateError::ReleaseMetadata(format!(
            "requested {requested}, but GitHub returned {release_version}"
        )));
    }
    let should_install = requested_version.map_or_else(
        || is_newer_version(&context.current_version, &release_version.to_string()),
        |requested| {
            Version::parse(&context.current_version).map_or(true, |current| current != *requested)
        },
    );
    if !should_install {
        return Ok(UpdateOutcome::UpToDate {
            method,
            version: context.current_version.clone(),
        });
    }

    let release_version = release_version.to_string();
    let asset_name = release_asset_name(
        &release_version,
        &context.os,
        &context.arch,
        &context.target_env,
    )?;
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == asset_name)
        .ok_or_else(|| UpdateError::MissingAsset(asset_name.clone()))?;
    let expected_digest = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or_else(|| UpdateError::MissingDigest(asset.name.clone()))?;
    let archive = runtime.fetch(&release_asset_url(&release_version, &asset.name))?;
    if !format!("{:x}", Sha256::digest(&archive)).eq_ignore_ascii_case(expected_digest) {
        return Err(UpdateError::Integrity(asset.name.clone()));
    }

    let binary = extract_binary(&asset.name, &archive)?;
    runtime.replace_executable(&context.executable, &binary)?;
    Ok(UpdateOutcome::Updated {
        method,
        previous_version: context.current_version.clone(),
        new_version: release_version,
    })
}

fn display_command(program: &str, args: &[&str]) -> String {
    std::iter::once(program)
        .chain(args.iter().copied())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod download_tests {
    use super::*;

    #[test]
    fn system_fetch_accepts_an_archive_above_ureqs_default_limit() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let chunk = vec![42u8; 1024 * 1024];
        let server = std::thread::spawn(move || -> std::io::Result<()> {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.set_write_timeout(Some(Duration::from_secs(5)))?;
            let mut request = BufReader::new(&stream);
            let mut line = String::new();
            while request.read_line(&mut line)? != 0 && line != "\r\n" {
                line.clear();
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                11 * chunk.len()
            )?;
            for _ in 0..11 {
                stream.write_all(&chunk)?;
            }
            Ok(())
        });
        let body = SystemRuntime
            .fetch(&format!("http://{address}/release.tar.gz"))
            .unwrap();
        server.join().unwrap().unwrap();
        assert_eq!(body.len(), 11 * 1024 * 1024);
        assert!(body.iter().all(|byte| *byte == 42));
    }
}

#[cfg(test)]
mod tests;
