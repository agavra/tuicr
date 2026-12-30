//! Interactive copies run off the UI thread, so a stalled clipboard helper never
//! freezes input. One copy runs at a time and only the latest request waits, so
//! an older copy can never overwrite a newer one. Copies made while quitting
//! stay synchronous.

use std::thread::JoinHandle;

use super::*;
use crate::output::markdown::{BackgroundCopy, ClipboardCopy, CopyMethod, copy_text_off_thread};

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

    /// Join the running copy, blocking until it ends. A copy that a newer one
    /// replaces starts that one and reports nothing.
    fn join(&mut self) -> Option<(CopyStatus, std::thread::Result<BackgroundCopy>)> {
        let (status, handle) = self.running.take()?;
        let done = handle.join();
        match self.next.take() {
            Some(job) => {
                self.start(job);
                None
            }
            None => Some((status, done)),
        }
    }

    /// Wait out the running copy and drop both it and the queued one.
    fn supersede(&mut self) {
        self.next = None;
        let _ = self.join();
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

    /// Call before a synchronous copy, so a background one cannot overwrite it.
    pub(crate) fn supersede_clipboard_copies(&mut self) {
        self.clipboard_jobs.supersede();
    }

    /// Report a finished background copy. Writes OSC 52 when it fell back to
    /// that, so call this between frames. Returns `true` when the status changed.
    pub fn poll_clipboard_copies(&mut self) -> bool {
        let finished = self
            .clipboard_jobs
            .running
            .as_ref()
            .is_some_and(|(_, handle)| handle.is_finished());
        if !finished {
            return false;
        }
        let Some((status, done)) = self.clipboard_jobs.join() else {
            return false;
        };
        match finish_copy(done) {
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

    /// Block until every background copy has landed, before the process exits.
    /// Warnings go to `pending_exit_warning`, as the status line is gone.
    pub fn flush_clipboard_copies(&mut self) {
        while self.clipboard_jobs.running.is_some() {
            let Some((_, done)) = self.clipboard_jobs.join() else {
                continue;
            };
            match finish_copy(done) {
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

fn finish_copy(done: std::thread::Result<BackgroundCopy>) -> Result<ClipboardCopy> {
    done.map_err(|_| TuicrError::Clipboard("clipboard copy thread panicked".to_string()))?
        .finish()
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

        assert!(jobs.join().is_none(), "a replaced copy must not report");
        let (_, done) = jobs.join().expect("the latest copy reports");
        assert!(finish_copy(done).unwrap().fallback_warning.is_none());
        assert!(jobs.join().is_none());
        assert_eq!(std::fs::read_to_string(log).unwrap(), "first,latest");
    }

    #[test]
    fn superseding_waits_for_the_running_copy_and_drops_the_queued_one() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("copied");
        let append = format!("cat >> '{}'", log.display());
        let mut jobs = ClipboardJobs::default();
        jobs.start(job("running", format!("sleep 1; {append}")));
        jobs.start(job("queued", append));

        jobs.supersede();

        assert!(jobs.running.is_none() && jobs.next.is_none());
        assert_eq!(std::fs::read_to_string(log).unwrap(), "running");
    }
}
