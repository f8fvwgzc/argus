//! What is known of an issue's work after its run (`GET board/issues/<id>/after`): the changes
//! against the base, conflicts, the pull request, the review and the newest flame-graph recording.
//! Kept per issue, with the rules of when the engine is asked.
//!
//! - **Without GitHub** on the board's own poll, while the page of that issue is open and the
//!   issue has a worktree. This reads only what is on this Mac.
//! - **With GitHub** (`remote=1`: the engine runs the user's `gh`) when the page opens, at most
//!   once in [`REMOTE_EVERY`] per issue, and whenever the user asks to check again. A page that
//!   opens after Repository > Changes was on the screen asks GitHub too: a pull request may have
//!   been made there.
//! - **An engine before 0.6.0** does not know the call. That is no error to show: the facts are
//!   absent then, and it is asked again once in [`RETRY`], since the engine may be a newer one by
//!   then.
//!
//! One question at a time. Nothing here is logged: the answer names files and a pull request.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::api::ApiError;
use crate::api::board::After;
use crate::ui::projects::data::Fetch;

/// GitHub is asked for an issue's pull request at most this often without the user's click.
pub const REMOTE_EVERY: Duration = Duration::from_secs(5 * 60);
/// How often an engine that does not know the call is asked again.
const RETRY: Duration = Duration::from_secs(60);

/// How the engine is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// What this Mac knows.
    Local,
    /// GitHub too (`remote=1`).
    Remote,
}

/// Whether to ask about the issue whose page is open, and how.
///
/// `opened`: the page was opened and GitHub was not asked since; `since_remote`: how long ago
/// GitHub was asked about this issue; `lacks`: the engine said lately that it does not know the
/// call; `back`: Repository > Changes was on the screen since GitHub was asked about this issue,
/// so a pull request may have been made there.
pub fn rule(has_worktree: bool, opened: bool, since_remote: Option<Duration>, lacks: bool, back: bool) -> Option<Ask> {
    if !has_worktree || lacks {
        return None;
    }
    let remote = opened && (back || since_remote.is_none_or(|ago| ago >= REMOTE_EVERY));
    Some(if remote { Ask::Remote } else { Ask::Local })
}

#[derive(Debug, Default)]
struct Known {
    facts: Option<Arc<After>>,
    /// Of the answer the facts were read from.
    hash: u64,
    /// When GitHub was asked about this issue last.
    remote_at: Option<Instant>,
}

/// The facts of every issue that was asked about, and what is on its way.
#[derive(Debug, Default)]
pub struct AfterFacts {
    known: HashMap<String, Known>,
    /// The issue whose page is open.
    open: Option<String>,
    /// Its page was opened and GitHub was not asked since.
    opened: bool,
    /// Issues the user wants checked again, oldest first.
    demanded: Vec<String>,
    /// The question that is on its way.
    asking: Option<(String, Ask)>,
    /// When the engine said that it does not know the call.
    lacking: Option<Instant>,
    /// When Repository > Changes was on the screen last: where the user commits, pushes and
    /// makes a pull request.
    changes_at: Option<Instant>,
}

impl AfterFacts {
    /// What is known of an issue; `None`: nothing yet, or the engine cannot say.
    pub fn of(&self, issue: &str) -> Option<&Arc<After>> {
        self.known.get(issue)?.facts.as_ref()
    }

    /// GitHub is being asked about this issue, or will be at once.
    pub fn is_checking(&self, issue: &str) -> bool {
        self.demanded.iter().any(|id| id == issue)
            || self
                .asking
                .as_ref()
                .is_some_and(|(id, ask)| id == issue && *ask == Ask::Remote)
    }

    /// The engine said lately that it does not know the call: an engine before 0.6.0.
    pub fn engine_lacks_it(&self, now: Instant) -> bool {
        self.lacking.is_some_and(|at| now.duration_since(at) < RETRY)
    }

    /// The page of this issue is open now, or none is. True when another one was opened.
    pub fn page(&mut self, issue: Option<&str>) -> bool {
        if self.open.as_deref() == issue {
            return false;
        }
        self.open = issue.map(str::to_string);
        self.opened = issue.is_some();
        self.opened
    }

    /// Repository > Changes is on the screen now.
    pub fn saw_changes(&mut self, now: Instant) {
        self.changes_at = Some(now);
    }

    /// The user asks to check this issue again, with GitHub.
    pub fn demand(&mut self, issue: &str) {
        if !self.demanded.iter().any(|id| id == issue) {
            self.demanded.push(issue.to_string());
        }
    }

    /// The user's wishes still wait.
    pub fn has_demands(&self) -> bool {
        !self.demanded.is_empty()
    }

    /// The next question, if one is due and none is on its way: the issue, how to ask, and the
    /// hash of the answer that is known. `has_worktree`: of the issue whose page is open.
    pub fn next(&mut self, has_worktree: bool, now: Instant) -> Option<(String, Ask, u64)> {
        if self.asking.is_some() {
            return None;
        }
        let (issue, ask) = if self.demanded.is_empty() {
            let issue = self.open.clone()?;
            let asked = self.known.get(&issue).and_then(|k| k.remote_at);
            let since = asked.map(|at| now.duration_since(at));
            let back = self.changes_at.is_some_and(|seen| asked.is_none_or(|at| seen > at));
            let ask = rule(has_worktree, self.opened, since, self.engine_lacks_it(now), back)?;
            (issue, ask)
        } else {
            (self.demanded.remove(0), Ask::Remote)
        };
        let known = self.known.entry(issue.clone()).or_default();
        if ask == Ask::Remote {
            known.remote_at = Some(now);
        }
        // Asked with GitHub or not: this opening of the page is answered by it. A page that is
        // opened again within the five minutes waits for the user's click, unless the user was
        // under Repository > Changes meanwhile.
        if self.open.as_deref() == Some(issue.as_str()) {
            self.opened = false;
        }
        self.asking = Some((issue.clone(), ask));
        Some((issue, ask, known.hash))
    }

    /// Takes the answer to the question that was on its way. True when what is shown changed.
    pub fn answered(&mut self, issue: &str, answer: Result<Fetch<After>, ApiError>, now: Instant) -> bool {
        let asked = self.asking.take();
        let checked = asked.is_some_and(|(_, ask)| ask == Ask::Remote);
        match answer {
            Ok(Fetch::Changed(facts, hash)) => {
                self.lacking = None;
                let known = self.known.entry(issue.to_string()).or_default();
                (known.facts, known.hash) = (Some(facts), hash);
                true
            }
            // The mark of a check that found nothing new goes all the same.
            Ok(Fetch::Unchanged) => checked,
            Err(error) if error.is_missing_endpoint() => {
                // Nothing of it can be right any more: an older engine took the place of this one.
                self.lacking = Some(now);
                let had = self.known.values().any(|known| known.facts.is_some());
                self.known.clear();
                self.demanded.clear();
                had || checked
            }
            // The engine is gone or the issue is: the board's own poll says so. What is known
            // stays until it answers again.
            Err(_) => checked,
        }
    }

    /// Forgets the issues that are gone.
    pub fn keep(&mut self, is_there: impl Fn(&str) -> bool) {
        self.known.retain(|id, _| is_there(id));
        self.demanded.retain(|id| is_there(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(files: i64) -> Result<Fetch<After>, ApiError> {
        let changes = crate::api::board::AfterChanges {
            files,
            ..Default::default()
        };
        let after = After {
            changes: Some(changes),
            ..Default::default()
        };
        Ok(Fetch::Changed(Arc::new(after), files as u64 + 1))
    }

    fn missing() -> Result<Fetch<After>, ApiError> {
        Err(ApiError::Status {
            status: 400,
            message: "no such endpoint".into(),
        })
    }

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn the_rule_of_when_to_ask_and_how() {
        // No worktree: the issue is still planned, there is nothing to say.
        assert_eq!(rule(false, true, None, false, false), None);
        // The page opens: with GitHub, unless it was asked within five minutes.
        assert_eq!(rule(true, true, None, false, false), Some(Ask::Remote));
        assert_eq!(rule(true, true, Some(4 * MINUTE), false, false), Some(Ask::Local));
        assert_eq!(rule(true, true, Some(REMOTE_EVERY), false, false), Some(Ask::Remote));
        // Back from Repository > Changes: with GitHub also within the five minutes.
        assert_eq!(rule(true, true, Some(MINUTE), false, true), Some(Ask::Remote));
        // The page stays open: every poll asks what this Mac knows, never GitHub.
        assert_eq!(rule(true, false, None, false, false), Some(Ask::Local));
        assert_eq!(rule(true, false, Some(60 * MINUTE), false, false), Some(Ask::Local));
        assert_eq!(rule(true, false, Some(MINUTE), false, true), Some(Ask::Local));
        // An older engine is left alone for a while.
        assert_eq!(rule(true, true, None, true, false), None);
        assert_eq!(rule(true, true, None, true, true), None);
    }

    #[test]
    fn a_page_opened_after_changes_were_on_the_screen_asks_github_again() {
        let (mut after, start) = (AfterFacts::default(), Instant::now());
        after.page(Some("a"));
        assert_eq!(after.next(true, start).map(|q| q.1), Some(Ask::Remote));
        after.answered("a", facts(1), start);
        // The user goes to Repository > Changes, makes the pull request there and comes back
        // after two minutes: GitHub is asked, so the page does not say "Create it under Changes".
        assert!(!after.page(None));
        after.saw_changes(start + MINUTE);
        assert!(after.page(Some("a")));
        assert_eq!(after.next(true, start + 2 * MINUTE).map(|q| q.1), Some(Ask::Remote));
        after.answered("a", facts(2), start + 2 * MINUTE);
        // Once: the next polls and the next opening are without GitHub again.
        assert_eq!(
            after
                .next(true, start + 2 * MINUTE + Duration::from_secs(4))
                .map(|q| q.1),
            Some(Ask::Local)
        );
        after.answered("a", Ok(Fetch::Unchanged), start + 3 * MINUTE);
        assert!(!after.page(None));
        assert!(after.page(Some("a")));
        assert_eq!(after.next(true, start + 3 * MINUTE).map(|q| q.1), Some(Ask::Local));
    }

    #[test]
    fn a_page_is_asked_about_with_github_once_and_then_without() {
        let (mut after, start) = (AfterFacts::default(), Instant::now());
        assert_eq!(after.next(true, start), None, "no page is open");
        assert!(after.page(Some("a")));
        assert!(!after.page(Some("a")), "the same page still");
        assert_eq!(after.next(true, start), Some(("a".into(), Ask::Remote, 0)));
        assert!(after.is_checking("a") && !after.is_checking("b"));
        assert_eq!(after.next(true, start), None, "one question at a time");
        assert!(after.answered("a", facts(3), start));
        assert!(!after.is_checking("a"));
        assert_eq!(after.of("a").unwrap().changes.as_ref().unwrap().files, 3);
        assert_eq!(after.of("b"), None);

        // The next polls: without GitHub, and the same answer changes nothing.
        let later = start + Duration::from_secs(4);
        assert_eq!(after.next(true, later), Some(("a".into(), Ask::Local, 4)));
        assert!(!after.answered("a", Ok(Fetch::Unchanged), later));
        // Also when the page stays open for an hour.
        let much_later = start + 60 * MINUTE;
        assert_eq!(after.next(true, much_later), Some(("a".into(), Ask::Local, 4)));
        assert!(after.answered("a", facts(5), much_later));
        assert_eq!(after.of("a").unwrap().changes.as_ref().unwrap().files, 5);
    }

    #[test]
    fn github_is_asked_at_most_once_in_five_minutes_for_an_issue_unless_the_user_asks() {
        let (mut after, start) = (AfterFacts::default(), Instant::now());
        after.page(Some("a"));
        assert_eq!(after.next(true, start).map(|q| q.1), Some(Ask::Remote));
        after.answered("a", facts(1), start);
        // Away and back after two minutes: what is known is shown, GitHub is left alone.
        assert!(!after.page(None));
        assert_eq!(after.next(true, start + MINUTE), None, "no page is open");
        assert!(after.page(Some("a")));
        assert_eq!(after.next(true, start + 2 * MINUTE).map(|q| q.1), Some(Ask::Local));
        after.answered("a", Ok(Fetch::Unchanged), start + 2 * MINUTE);
        // Another issue has its own five minutes.
        assert!(after.page(Some("b")));
        assert_eq!(after.next(true, start + 3 * MINUTE), Some(("b".into(), Ask::Remote, 0)));
        after.answered("b", facts(2), start + 3 * MINUTE);
        // Back to the first after six minutes: GitHub again.
        assert!(after.page(Some("a")));
        assert_eq!(after.next(true, start + 6 * MINUTE).map(|q| q.1), Some(Ask::Remote));
        after.answered("a", Ok(Fetch::Unchanged), start + 6 * MINUTE);

        // "Check again" asks GitHub whenever it is pressed, and counts as the last time.
        after.demand("a");
        after.demand("a");
        assert!(after.is_checking("a") && after.has_demands());
        assert_eq!(after.next(true, start + 7 * MINUTE), Some(("a".into(), Ask::Remote, 2)));
        assert!(!after.has_demands() && after.is_checking("a"));
        assert!(
            after.answered("a", Ok(Fetch::Unchanged), start + 7 * MINUTE),
            "the mark of the check goes"
        );
        assert!(!after.is_checking("a"));
        assert!(!after.page(None));
        assert!(after.page(Some("a")));
        assert_eq!(after.next(true, start + 8 * MINUTE).map(|q| q.1), Some(Ask::Local));
    }

    #[test]
    fn an_issue_without_a_worktree_is_asked_about_once_it_has_one() {
        let (mut after, start) = (AfterFacts::default(), Instant::now());
        after.page(Some("a"));
        assert_eq!(after.next(false, start), None, "it is still planned");
        assert_eq!(after.next(false, start + MINUTE), None);
        // The work starts while the page is open: this opening was not answered yet.
        assert_eq!(after.next(true, start + 2 * MINUTE), Some(("a".into(), Ask::Remote, 0)));
    }

    #[test]
    fn an_older_engine_is_no_error_and_the_facts_are_absent() {
        let (mut after, start) = (AfterFacts::default(), Instant::now());
        after.page(Some("a"));
        after.next(true, start);
        after.answered("a", facts(3), start);
        assert!(after.of("a").is_some());
        // The engine was replaced by an older one.
        after.next(true, start + MINUTE);
        assert!(after.answered("a", missing(), start + MINUTE), "what was shown goes");
        assert_eq!(after.of("a"), None);
        assert!(after.engine_lacks_it(start + MINUTE));
        // It is left alone for a minute, then asked again: it may be a newer one by then.
        assert_eq!(after.next(true, start + MINUTE + Duration::from_secs(30)), None);
        assert!(!after.engine_lacks_it(start + 3 * MINUTE));
        assert_eq!(after.next(true, start + 3 * MINUTE).map(|q| q.0), Some("a".into()));
        assert!(!after.answered("a", missing(), start + 3 * MINUTE), "nothing was shown");
        // The user's click is still tried, and is no error either.
        after.demand("a");
        assert_eq!(
            after
                .next(true, start + 3 * MINUTE + Duration::from_secs(1))
                .map(|q| q.1),
            Some(Ask::Remote)
        );
        assert!(after.answered("a", missing(), start + 4 * MINUTE));
        assert_eq!(after.of("a"), None);
        assert!(!after.is_checking("a"));
    }

    #[test]
    fn an_engine_that_is_gone_keeps_what_is_known() {
        let (mut after, start) = (AfterFacts::default(), Instant::now());
        after.page(Some("a"));
        after.next(true, start);
        after.answered("a", facts(3), start);
        after.next(true, start + MINUTE);
        let gone = Err(ApiError::Unreachable("Argus is not running.".into()));
        assert!(!after.answered("a", gone, start + MINUTE));
        assert!(after.of("a").is_some());
        assert!(!after.engine_lacks_it(start + MINUTE));
        // An issue that was deleted is forgotten.
        after.demand("a");
        after.keep(|id| id != "a");
        assert_eq!(after.of("a"), None);
        assert!(!after.has_demands());
    }
}
