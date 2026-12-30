//! A word on stderr when a command has been silent for long.
//!
//! Only time spent on the network counts, not that in which a person reads a
//! plan or signs in.

use std::future::Future;
use std::io::Write;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use tokio::time::Instant;

/// How long a command may say nothing, at first and after its first word.
const FIRST: Duration = Duration::from_secs(10);
const LATER: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct Quiet(Mutex<State>);

#[derive(Debug)]
struct State {
    /// Spent on the network since the last word.
    silent: Duration,
    allowed: Duration,
    later: Duration,
    answers: u64,
    /// The bytes of a file: which way, how many, and of how many.
    moved: Option<(&'static str, u64, Option<u64>)>,
}

impl Default for Quiet {
    fn default() -> Self {
        Self::new(FIRST, LATER)
    }
}

impl Quiet {
    fn new(first: Duration, later: Duration) -> Self {
        Self(Mutex::new(State {
            silent: Duration::ZERO,
            allowed: first,
            later,
            answers: 0,
            moved: None,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Something else was said just now.
    pub fn spoke(&self) {
        let mut state = self.state();
        state.silent = Duration::ZERO;
        state.allowed = state.later;
    }

    pub fn answered(&self) {
        self.state().answers += 1;
    }

    /// How much of a file has been `received` or `sent`.
    pub fn moved(&self, way: &'static str, bytes: u64, of: Option<u64>) {
        self.state().moved = Some((way, bytes, of));
    }

    /// The file is through.
    pub fn arrived(&self) {
        self.state().moved = None;
    }

    /// Does `work`, and says so each time that it has been silent for long.
    pub async fn watch<T>(&self, work: impl Future<Output = T>, log: &mut (dyn Write + Send)) -> T {
        tokio::pin!(work);
        loop {
            let started = Instant::now();
            let left = {
                let state = self.state();
                state.allowed.saturating_sub(state.silent)
            };
            if left.is_zero() {
                // The last request ended just as this fell due.
                self.speak(log);
                continue;
            }
            tokio::select! {
                biased;
                done = &mut work => {
                    self.state().silent += started.elapsed();
                    return done;
                }
                () = tokio::time::sleep(left) => {
                    self.speak(log);
                }
            }
        }
    }

    fn speak(&self, log: &mut (dyn Write + Send)) {
        // The work matters more than this.
        let _ = writeln!(log, "{}", self.note());
        self.spoke();
    }

    fn note(&self) -> String {
        let state = self.state();
        let megabytes = |bytes: u64| bytes / 1_000_000;
        match state.moved {
            Some((way, bytes, Some(of))) => format!(
                "note: still working, {} of {} MB {way}",
                megabytes(bytes),
                megabytes(of)
            ),
            Some((way, bytes, None)) => {
                format!("note: still working, {} MB {way}", megabytes(bytes))
            }
            None => format!(
                "note: still working, {} {} from Microsoft so far",
                state.answers,
                if state.answers == 1 {
                    "answer"
                } else {
                    "answers"
                }
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOMENT: Duration = Duration::from_millis(40);

    #[tokio::test]
    async fn many_short_requests_are_as_silent_as_a_long_one() {
        let quiet = Quiet::new(MOMENT, Duration::from_secs(60));
        let mut log = Vec::new();
        for _ in 0..8 {
            quiet.watch(tokio::time::sleep(MOMENT / 4), &mut log).await;
            quiet.answered();
        }
        let said = String::from_utf8(log).unwrap();
        assert_eq!(said.lines().count(), 1, "{said}");
        assert!(said.starts_with("note: still working, "), "{said}");
    }

    #[tokio::test]
    async fn a_note_that_fell_due_as_a_request_ended_is_not_lost() {
        let quiet = Quiet::new(MOMENT, Duration::from_secs(60));
        quiet.state().silent = MOMENT;
        let mut log = Vec::new();
        for _ in 0..2 {
            quiet.watch(std::future::ready(()), &mut log).await;
        }
        assert_eq!(String::from_utf8(log).unwrap().lines().count(), 1);
    }

    #[tokio::test]
    async fn a_long_request_is_told_of_again_and_a_person_is_not_counted() {
        let quiet = Quiet::new(MOMENT, MOMENT);
        let mut log = Vec::new();
        // Nothing is waited for on the network here.
        tokio::time::sleep(MOMENT * 2).await;
        quiet.watch(std::future::ready(()), &mut log).await;
        assert!(log.is_empty());
        quiet.moved("received", 120_000_000, Some(500_000_000));
        // Long enough for a second note on a machine whose timers are slow.
        quiet.watch(tokio::time::sleep(MOMENT * 25), &mut log).await;
        let said = String::from_utf8(log).unwrap();
        assert!(said.lines().count() >= 2, "{said}");
        assert!(said.contains("120 of 500 MB received"), "{said}");
    }
}
