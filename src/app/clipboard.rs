//! Interactive copies run off the UI thread, so a stalled clipboard helper never
//! freezes input. One copy runs at a time and only the latest request waits, so
//! an older copy can never overwrite a newer one. Copies made while quitting
//! stay synchronous.

use std::io::Write;
use std::thread::JoinHandle;

use super::*;
use crate::output::markdown::{
    BackgroundCopy, ClipboardCopy, CopyMethod, FinishedCopy, copy_text_off_thread,
    copy_text_to_clipboard_with,
};

/// What the status line says once a copy finishes.
pub(crate) enum CopyStatus {
    Review,
    Comment,
    Url(String),
    Selection(usize),
}

struct CopyJob {
    text: String,
    status: CopyStatus,
    order: Option<Vec<CopyMethod>>,
    command: Option<String>,
}

#[derive(Default)]
pub(crate) struct ClipboardJobs {
    running: Option<(CopyStatus, JoinHandle<BackgroundCopy>)>,
    next: Option<CopyJob>,
}

impl ClipboardJobs {
    fn start(&mut self, job: CopyJob) {
        if self.running.is_some() {
            self.next = Some(job);
            return;
        }
        let CopyJob {
            text,
            status,
            order,
            command,
        } = job;
        let handle = std::thread::spawn(move || {
            copy_text_off_thread(text, order.as_deref(), command.as_deref())
        });
        self.running = Some((status, handle));
    }

    /// Join the running copy, blocking until it ends, and write any OSC 52 it
    /// left to `terminal`. Reports nothing when another copy takes over: a
    /// newer one, or the methods left after a failed OSC 52 write.
    fn join(&mut self, terminal: &mut impl Write) -> Option<(CopyStatus, Result<ClipboardCopy>)> {
        let (status, handle) = self.running.take()?;
        let done = handle.join();
        if let Some(job) = self.next.take() {
            self.start(job);
            return None;
        }
        let Ok(done) = done else {
            let e = TuicrError::Clipboard("clipboard copy thread panicked".to_string());
            return Some((status, Err(e)));
        };
        match done.finish(terminal) {
            FinishedCopy::Done(result) => Some((status, result)),
            FinishedCopy::Retry(retry) => {
                self.running = Some((status, std::thread::spawn(move || retry.run())));
                None
            }
        }
    }

    /// Run the synchronous `copy` made while quitting, after the running one so
    /// that one cannot overwrite it. Success drops the background copies; on
    /// failure the app stays open and they carry on.
    fn exit_copy<T>(&mut self, copy: impl FnOnce() -> Result<T>) -> Result<T> {
        if let Some((_, handle)) = &self.running {
            while !handle.is_finished() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let copied = copy()?;
        *self = Self::default();
        Ok(copied)
    }
}

impl App {
    /// Copy `text` in the background; [`Self::poll_clipboard_copies`] reports it.
    pub(crate) fn start_copy(&mut self, text: String, status: CopyStatus) {
        self.clipboard_jobs.start(CopyJob {
            text,
            status,
            order: self.clipboard_override.clone(),
            command: self.clipboard_command.clone(),
        });
    }

    /// Copy `text` synchronously on the way out; see [`ClipboardJobs::exit_copy`].
    pub(crate) fn copy_before_quit(&mut self, text: &str) -> Result<ClipboardCopy> {
        let order = self.clipboard_override.as_deref();
        let command = self.clipboard_command.as_deref();
        self.clipboard_jobs
            .exit_copy(|| copy_text_to_clipboard_with(text, order, command))
    }

    /// Report a finished background copy. Writes OSC 52 to `terminal` when it
    /// fell back to that, so call this between frames. Returns `true` when the
    /// status changed.
    pub fn poll_clipboard_copies(&mut self, terminal: &mut impl Write) -> bool {
        let finished = self
            .clipboard_jobs
            .running
            .as_ref()
            .is_some_and(|(_, handle)| handle.is_finished());
        if !finished {
            return false;
        }
        let Some((status, done)) = self.clipboard_jobs.join(terminal) else {
            return false;
        };
        match done {
            Ok(copy) => {
                let message = match &status {
                    CopyStatus::Review => copy.message("Review"),
                    CopyStatus::Comment => copy.message("Comment"),
                    CopyStatus::Url(url) => copy.message(url),
                    CopyStatus::Selection(chars) => format!("Copied {chars} chars"),
                };
                self.set_copy_status(&copy, message);
            }
            Err(e) => match status {
                CopyStatus::Url(_) => self.set_warning(format!("Failed to copy PR URL: {e}")),
                _ => self.set_warning(format!("{e}")),
            },
        }
        true
    }

    /// Block until every background copy has landed, before the TUI is torn
    /// down: an OSC 52 fallback still has to reach `terminal`. Warnings go to
    /// `pending_exit_warning`, as the status line is about to go.
    pub fn flush_clipboard_copies(&mut self, terminal: &mut impl Write) {
        while self.clipboard_jobs.running.is_some() {
            let Some((_, done)) = self.clipboard_jobs.join(terminal) else {
                continue;
            };
            match done {
                Ok(ClipboardCopy {
                    fallback_warning: Some(warning),
                    ..
                }) => self.pending_exit_warning = Some(warning),
                Ok(_) => {}
                Err(e) => self.pending_exit_warning = Some(e.to_string()),
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn job(text: &str, command: String) -> CopyJob {
        CopyJob {
            text: text.to_string(),
            status: CopyStatus::Comment,
            order: None,
            command: Some(command),
        }
    }

    #[test]
    fn starting_does_not_wait_and_only_the_latest_queued_copy_runs() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("copied");
        let append = format!("cat >> '{}'", log.display());
        let mut jobs = ClipboardJobs::default();

        let started = Instant::now();
        jobs.start(job("first,", format!("sleep 2; {append}")));
        jobs.start(job("replaced,", append.clone()));
        jobs.start(job("latest", append));
        assert!(started.elapsed() < Duration::from_secs(1), "start blocked");

        assert!(
            jobs.join(&mut std::io::sink()).is_none(),
            "a replaced copy must not report"
        );
        let (_, done) = jobs
            .join(&mut std::io::sink())
            .expect("the latest copy reports");
        assert!(done.unwrap().fallback_warning.is_none());
        assert!(jobs.join(&mut std::io::sink()).is_none());
        assert_eq!(std::fs::read_to_string(log).unwrap(), "first,latest");
    }

    #[test]
    fn a_successful_exit_copy_waits_for_the_running_copy_and_drops_the_queued_one() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("copied");
        let append = format!("cat >> '{}'", log.display());
        let mut jobs = ClipboardJobs::default();
        jobs.start(job("running,", format!("sleep 1; {append}")));
        jobs.start(job("queued", append));

        jobs.exit_copy(|| {
            assert_eq!(std::fs::read_to_string(&log).unwrap(), "running,");
            Ok(())
        })
        .unwrap();

        assert!(jobs.running.is_none() && jobs.next.is_none());
        assert_eq!(std::fs::read_to_string(log).unwrap(), "running,");
    }

    #[test]
    fn a_failed_exit_copy_keeps_the_queued_copy() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("copied");
        let append = format!("cat >> '{}'", log.display());
        let mut jobs = ClipboardJobs::default();
        jobs.start(job("running,", format!("sleep 1; {append}")));
        jobs.start(job("queued", append));

        let failed: Result<()> =
            jobs.exit_copy(|| Err(TuicrError::Clipboard("no clipboard".to_string())));

        assert!(failed.is_err());
        while jobs.running.is_some() {
            jobs.join(&mut std::io::sink());
        }
        assert_eq!(std::fs::read_to_string(log).unwrap(), "running,queued");
    }
}
