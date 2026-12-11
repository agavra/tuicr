//! OSC 7577, the Program Resume Protocol: tells a terminal that sets
//! `OSC7577_TOKEN` which command reopens this review, so it can bring tuicr
//! back after a restart, and clears that record when the user quits.
//! Spec: <https://www.superlogical.com/rex/docs/build/program-resume>.

use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

const TOKEN_ENV: &str = "OSC7577_TOKEN";
const PREFIX: &str = "\x1b]7577;";
const TERMINATOR: &str = "\x1b\\";
/// The smallest limits every terminal accepts; a longer report would be ignored.
const MAX_BYTES: usize = 2048;
const MAX_ARGS: usize = 64;

pub struct ResumeReporter {
    token: String,
    pid: u32,
    /// `argv=…:cwd=…`, or `None` when this run cannot be resumed.
    command: Option<String>,
}

impl ResumeReporter {
    /// Takes the token out of the environment so the git, editor and forge
    /// processes tuicr starts never see it.
    /// Returns `None` when the terminal does not speak OSC 7577.
    ///
    /// # Safety
    ///
    /// Removes an environment variable, so the same rules as
    /// [`std::env::remove_var`] apply: no other thread may read or write the
    /// environment at the same time. Call it before any thread starts.
    pub unsafe fn take_from_env() -> Option<Self> {
        let token = std::env::var(TOKEN_ENV).ok();
        // SAFETY: the caller guarantees no other thread touches the environment.
        unsafe { std::env::remove_var(TOKEN_ENV) };
        let token = token.filter(|t| valid_token(t))?;
        let args: Option<Vec<String>> = std::env::args_os().map(|a| a.into_string().ok()).collect();
        let command = args.and_then(|mut args| {
            let first = args.first()?;
            // A relative path would not resolve where the terminal reruns it.
            if !(Path::new(first).is_absolute() || is_bare_name(first)) {
                args[0] = std::env::current_exe()
                    .ok()?
                    .into_os_string()
                    .into_string()
                    .ok()?;
            }
            let cwd = std::env::current_dir()
                .ok()?
                .into_os_string()
                .into_string()
                .ok()?;
            encode_command(&args, &cwd)
        });
        Some(Self {
            token,
            pid: std::process::id(),
            command,
        })
    }

    /// Never resume this run, e.g. a diff read from stdin that a rerun cannot get back.
    pub fn forget_command(&mut self) {
        self.command = None;
    }

    /// Reports the resume command, or clears the record when there is none.
    pub fn report<W: Write>(&self, writer: &mut W) -> std::io::Result<()> {
        match &self.command {
            Some(command) => self.send(writer, command),
            None => self.send(writer, "clear=1"),
        }
    }

    /// Clears the record: the user ended tuicr, so it should not come back.
    /// A no-op when there is no command: `report` already cleared it.
    pub fn clear<W: Write>(&self, writer: &mut W) -> std::io::Result<()> {
        if self.command.is_none() {
            return Ok(());
        }
        self.send(writer, "clear=1")
    }

    fn send<W: Write>(&self, writer: &mut W, fields: &str) -> std::io::Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let sequence = encode(&self.token, self.pid, time, fields);
        if sequence.len() > MAX_BYTES {
            return self.send(writer, "clear=1");
        }
        writer.write_all(sequence.as_bytes())?;
        writer.flush()
    }
}

fn valid_token(token: &str) -> bool {
    (22..=64).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_bare_name(arg: &str) -> bool {
    !arg.is_empty() && !arg.starts_with('-') && !arg.contains(std::path::is_separator)
}

/// `argv=…:cwd=…`, or `None` when the protocol cannot carry this command.
fn encode_command(args: &[String], cwd: &str) -> Option<String> {
    let has_control = |s: &str| s.chars().any(char::is_control);
    if args.first().is_none_or(|first| first.is_empty())
        || args.len() > MAX_ARGS
        || args.iter().any(|a| has_control(a))
        || has_control(cwd)
        || !Path::new(cwd).is_absolute()
    {
        return None;
    }
    let argv: Vec<String> = args.iter().map(|a| STANDARD.encode(a)).collect();
    Some(format!(
        "argv={}:cwd={}",
        argv.join(","),
        STANDARD.encode(cwd)
    ))
}

fn encode(token: &str, pid: u32, time: u64, fields: &str) -> String {
    let body = format!("pid={pid}:time={time}:{fields}");
    let mac = Sha256::digest(format!("{body}:{token}"));
    let mac: String = mac.iter().map(|b| format!("{b:02x}")).collect();
    format!("{PREFIX}{body}:mac={mac}{TERMINATOR}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "dummy-token-replace-me";

    // The spec's published examples, byte for byte.
    #[test]
    fn encodes_the_spec_report_example() {
        let fields = encode_command(&["lazygit".to_string()], "/home/user/src/project").unwrap();
        assert_eq!(
            encode(TOKEN, 74877, 1795543200, &fields),
            "\x1b]7577;pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==:mac=35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1\x1b\\"
        );
    }

    #[test]
    fn encodes_the_spec_clear_example() {
        assert_eq!(
            encode(TOKEN, 74877, 1795543200, "clear=1"),
            "\x1b]7577;pid=74877:time=1795543200:clear=1:mac=c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93\x1b\\"
        );
    }

    #[test]
    fn refuses_commands_the_protocol_cannot_carry() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(encode_command(&args(&["tuicr", "-r", "a\nb"]), "/repo").is_none());
        assert!(encode_command(&args(&["tuicr"]), "repo").is_none());
        assert!(encode_command(&vec!["x".to_string(); MAX_ARGS + 1], "/repo").is_none());
        assert!(encode_command(&[], "/repo").is_none());
        assert!(encode_command(&args(&["", "-r", "@"]), "/repo").is_none());
    }

    #[test]
    fn checks_token_shape_and_bare_names() {
        assert!(valid_token(TOKEN));
        assert!(!valid_token("short"));
        assert!(!valid_token("has space in the token here"));
        assert!(is_bare_name("tuicr"));
        assert!(!is_bare_name("./tuicr"));
        assert!(!is_bare_name("-tuicr"));
    }

    #[test]
    fn quitting_sends_nothing_when_start_already_cleared() {
        let reporter = ResumeReporter {
            token: TOKEN.to_string(),
            pid: 1,
            command: None,
        };
        let mut out = Vec::new();
        reporter.clear(&mut out).unwrap();
        assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));
    }

    #[test]
    fn an_oversized_report_becomes_a_clear() {
        let reporter = ResumeReporter {
            token: TOKEN.to_string(),
            pid: 1,
            command: encode_command(&["tuicr".to_string(), "x".repeat(MAX_BYTES)], "/repo"),
        };
        let mut out = Vec::new();
        reporter.report(&mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains(":clear=1:mac="), "{out}");
    }
}
