//! What is on its way to the daemon, and which answers still count meanwhile.

use std::collections::HashMap;

use gpui::SharedString;

use crate::api::ApiError;
use crate::api::board::{BoardResponse, Issue, IssueRun};

#[derive(Debug, Default)]
pub struct Pending {
    /// Raised by every change; an answer asked for before it is stale.
    changes: u64,
    /// Changes the daemon has not answered: no poll counts until it has.
    sending: usize,
    /// Issues whose run is being prepared. The answer to its start comes after the code was read
    /// and the worktree made, so polls count meanwhile: they say how far it is.
    preparing: HashMap<String, Preparing>,
}

#[derive(Debug, Default)]
struct Preparing {
    /// The run the issue showed before.
    before: IssueRun,
    /// What the user said, shown until the conversation has it.
    said: SharedString,
}

impl Pending {
    pub fn changes(&self) -> u64 {
        self.changes
    }

    pub fn is_stale(&self, changes: u64) -> bool {
        self.sending > 0 || changes != self.changes
    }

    pub fn sent(&mut self) {
        self.changes += 1;
        self.sending += 1;
    }

    pub fn answered(&mut self) {
        self.sending -= 1;
    }

    /// A run is asked for with these words; `before` is what the issue showed until then.
    pub fn run_sent(&mut self, issue: &str, before: IssueRun, said: SharedString) {
        self.changes += 1;
        self.preparing.insert(issue.to_string(), Preparing { before, said });
    }

    /// What the user said to start the run that is being prepared.
    pub fn said(&self, issue: &str) -> Option<&SharedString> {
        self.preparing.get(issue).map(|run| &run.said)
    }

    /// The daemon answered, or is gone. Gives what the issue shows again when the run did not start.
    pub fn run_answered(&mut self, issue: &str) -> IssueRun {
        self.changes += 1;
        self.preparing.remove(issue).unwrap_or_default().before
    }

    /// Keeps the run of an issue as it is `shown` when `news` is from before the daemon had it.
    pub fn keep_run(&self, news: &mut Issue, shown: Option<&Issue>) {
        if news.is_running() || !self.preparing.contains_key(&news.id) {
            return;
        }
        if let Some(shown) = shown.filter(|issue| issue.is_running()) {
            news.run = shown.run.clone();
        }
    }

    /// [`Self::keep_run`] for a whole board.
    pub fn keep_runs(&self, news: &mut BoardResponse, shown: &[Issue]) {
        for issue in news.issues.iter_mut().filter(|i| self.preparing.contains_key(&i.id)) {
            self.keep_run(issue, shown.iter().find(|old| old.id == issue.id));
        }
    }

    pub fn is_preparing(&self) -> bool {
        !self.preparing.is_empty()
    }
}

/// What to say about a run that did not start: nothing when it was the user who stopped it.
pub fn not_started(error: &ApiError) -> Option<String> {
    let why = error.to_string();
    (!why.contains("the run was stopped before it started")).then_some(why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(id: &str, state: &str, last: &str) -> Issue {
        let mut issue = Issue {
            id: id.into(),
            ..Default::default()
        };
        (issue.run.state, issue.run.last) = (state.into(), last.into());
        issue
    }

    #[test]
    fn polls_count_while_a_run_is_prepared_and_not_while_a_change_is_sent() {
        let mut pending = Pending::default();
        let before = pending.changes();
        pending.run_sent("a", IssueRun::default(), "Why?".into());
        assert!(pending.is_stale(before), "asked for before the run was started");
        let meanwhile = pending.changes();
        assert!(!pending.is_stale(meanwhile), "it says how far the run is");
        pending.sent();
        assert!(pending.is_stale(pending.changes()));
        pending.answered();
        assert!(!pending.is_stale(pending.changes()));
        pending.run_answered("a");
        assert!(pending.is_stale(meanwhile));
    }

    #[test]
    fn a_run_is_shown_from_the_click_on_and_then_what_the_daemon_says_of_it() {
        let mut pending = Pending::default();
        let failed = issue("a", "failed", "Ended").run;
        pending.run_sent("a", failed.clone(), "Why?".into());
        assert_eq!(pending.said("a").map(|said| said.as_ref()), Some("Why?"));
        assert_eq!(pending.said("b"), None);
        let shown = [issue("a", "running", ""), issue("b", "running", "cargo test")];
        let mut early = BoardResponse {
            issues: vec![issue("a", "idle", ""), issue("b", "idle", "")],
            ..Default::default()
        };
        pending.keep_runs(&mut early, &shown);
        assert!(early.issues[0].is_running(), "the daemon does not have it yet");
        assert!(!early.issues[1].is_running(), "this one has ended");

        let mut reading = issue("a", "running", "Reading the code");
        pending.keep_run(&mut reading, Some(&shown[0]));
        assert_eq!(reading.run.last, "Reading the code");

        assert_eq!(pending.run_answered("a"), failed, "shown again when it did not start");
        assert_eq!(pending.said("a"), None);
        let mut stopped = issue("a", "idle", "");
        pending.keep_run(&mut stopped, Some(&shown[0]));
        assert!(!stopped.is_running());
    }

    #[test]
    fn a_run_the_user_stopped_is_no_problem() {
        let refused = |message: &str| ApiError::Status {
            status: 400,
            message: message.into(),
        };
        assert_eq!(not_started(&refused("the run was stopped before it started")), None);
        let full = "4 runs are active already, stop one or wait until one ends";
        assert_eq!(not_started(&refused(full)).as_deref(), Some(full));
    }
}
