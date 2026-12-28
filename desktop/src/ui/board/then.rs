//! What comes after the run, in words: the lines of the group "Then" in an issue's panel
//! (Changes, Flame graph, Pull request, Review), and the two texts that are put into the message
//! box so that the user can ask for a repair.
//!
//! The facts are those of `GET board/issues/<id>/after` ([`After`]). `None` means the engine said
//! nothing (it is one before 0.6.0, or it was not asked yet): every line then only says where
//! the click leads. Nothing here sends anything: a text goes into the box, and the user reads it,
//! changes it and sends it.

use crate::api::board::After;
use crate::api::reviewer::Finding;
use crate::ui::projects::style;
use crate::ui::widgets::{counted, n, when_short};

/// How many conflict files a line names before it counts the rest.
const NAMED: usize = 3;

/// Changes: how many files and lines the work changed against its base.
pub fn changes_line(after: Option<&After>) -> String {
    let Some(after) = after else {
        return "Show what changed".into();
    };
    match &after.changes {
        None => "No changes found".into(),
        Some(changes) if changes.files <= 0 => "No changes yet".into(),
        Some(changes) => format!(
            "{} · +{} \u{2212}{}",
            counted(changes.files, "file"),
            n(changes.added),
            n(changes.removed)
        ),
    }
}

/// Flame graph: the newest recording of the repository and when it was made.
pub fn flame_line(after: Option<&After>, now: i64) -> String {
    let Some(after) = after else {
        return "Open the flame graph".into();
    };
    match &after.profile {
        None => "No recording yet".into(),
        Some(profile) => {
            let when = when_short(profile.recorded_at, now);
            match profile.name.trim() {
                "" => format!("Recorded {when}"),
                name => format!("{name} · {when}"),
            }
        }
    }
}

/// Pull request: its number, its state, and whether GitHub can merge it.
pub fn pull_line(after: Option<&After>) -> String {
    let Some(pull) = after.and_then(|after| after.pull_request.as_ref()) else {
        return "Create it under Changes".into();
    };
    let state = match pull.state.as_str() {
        "" => "open",
        state => state,
    };
    let merge = match pull.mergeable.as_str() {
        _ if !pull.is_open() => None,
        "yes" => Some("can be merged"),
        "no" => Some("has conflicts"),
        _ => None,
    };
    match merge {
        Some(merge) => format!("#{} · {state} · {merge}", pull.number),
        None => format!("#{} · {state}", pull.number),
    }
}

/// Review: how it stands and what it found.
pub fn review_line(after: Option<&After>) -> String {
    let Some(review) = after.and_then(|after| after.review.as_ref()) else {
        return "Start a review".into();
    };
    match (review.state.as_str(), review.findings) {
        ("running", _) => "Running".into(),
        ("failed", 0) => "Failed".into(),
        ("stopped", 0) => "Stopped".into(),
        (_, 0) => "No findings".into(),
        (_, findings) => counted(findings, "finding"),
    }
}

/// The small line under "Pull request": "Checking" while GitHub is asked, also before anything
/// is known; "Check again" once the engine has said something. `None`: an engine before 0.6.0,
/// which has nothing to check.
pub fn check_line(known: bool, checking: bool) -> Option<&'static str> {
    match (checking, known) {
        (true, _) => Some("Checking"),
        (false, true) => Some("Check again"),
        (false, false) => None,
    }
}

/// What a review of an issue's work is started on: its pull request while that is open, else
/// its worktree.
pub fn review_target(after: Option<&After>, worktree: Option<&str>) -> (Option<i64>, Option<String>) {
    let open = after
        .and_then(|after| after.pull_request.as_ref())
        .filter(|pull| pull.state == "open");
    match open {
        Some(pull) => (Some(pull.number), None),
        None => (None, worktree.filter(|path| !path.is_empty()).map(str::to_string)),
    }
}

/// The base branch as a line names it.
fn base_name(base: &str) -> &str {
    match base.trim() {
        "" => "the base branch",
        base => base,
    }
}

/// The quiet line about conflicts: which files do not merge into the base. `None` when the
/// facts name no conflict file.
pub fn conflicts_line(after: &After) -> Option<String> {
    let files = &after.conflicts.as_ref().filter(|c| !c.files.is_empty())?.files;
    let mut names: Vec<String> = files
        .iter()
        .take(NAMED)
        .map(|f| style::base_name(f).to_string())
        .collect();
    if files.len() > NAMED {
        names.push(format!("{} more", files.len() - NAMED));
    }
    let verb = if files.len() == 1 { "conflicts" } else { "conflict" };
    Some(format!(
        "{} {verb} with {}: {}",
        counted(files.len(), "file"),
        base_name(&after.base),
        names.join(", ")
    ))
}

/// The tooltip of that line: every file that conflicts with its whole path, one in a line. The
/// line itself has room for the names of the first few only.
pub fn conflicts_paths(after: &After) -> Option<String> {
    let files = &after.conflicts.as_ref().filter(|c| !c.files.is_empty())?.files;
    Some(files.join("\n"))
}

/// What "Ask Codex to fix the conflicts" puts into the message box: the base branch and every
/// file that conflicts.
pub fn conflicts_text(base: &str, files: &[String]) -> String {
    let base = base_name(base);
    let list: Vec<String> = files.iter().map(|file| format!("- {file}")).collect();
    format!(
        "This branch does not merge into {base} as it is. These files conflict:\n{}\n\nMerge {base} into this \
         branch, resolve the conflicts so that both changes keep working, and run the tests. Do not push.",
        list.join("\n")
    )
}

/// Where a finding is: `file:line`, `file:line-end`, the file alone, or nothing.
fn place(finding: &Finding) -> String {
    match (finding.file.trim(), finding.line, finding.end_line) {
        ("", ..) => String::new(),
        (file, line, _) if line <= 0 => file.to_string(),
        (file, line, end) if end > line => format!("{file}:{line}-{end}"),
        (file, line, _) => format!("{file}:{line}"),
    }
}

/// What "Ask Codex to fix the findings" puts into the message box: every finding of the review
/// that was not dismissed, with its file and line. `None` when none is left.
pub fn findings_text(findings: &[Finding]) -> Option<String> {
    let left: Vec<&Finding> = findings.iter().filter(|f| f.state != "dismissed").collect();
    if left.is_empty() {
        return None;
    }
    let lines: Vec<String> = left
        .iter()
        .enumerate()
        .map(|(at, finding)| {
            let parts = [place(finding), finding.title.trim().to_string()];
            let parts: Vec<&str> = parts.iter().map(String::as_str).filter(|p| !p.is_empty()).collect();
            format!("{}. {}", at + 1, parts.join(" "))
        })
        .collect();
    let found = match left.len() {
        1 => "The review found 1 thing".to_string(),
        many => format!("The review found {many} things"),
    };
    Some(format!(
        "{found}:\n{}\n\nFix those that are right and run the tests. Say which ones you leave, and why. Do not push.",
        lines.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::board::{AfterChanges, AfterConflicts, AfterProfile, AfterPull, AfterReview};

    #[test]
    fn the_line_under_the_pull_request_says_when_github_is_asked() {
        assert_eq!(
            check_line(false, true),
            Some("Checking"),
            "the first question, nothing known yet"
        );
        assert_eq!(check_line(true, true), Some("Checking"));
        assert_eq!(check_line(true, false), Some("Check again"));
        assert_eq!(check_line(false, false), None);
    }

    #[test]
    fn a_review_is_of_the_open_pull_request_else_of_the_worktree() {
        let tree = Some("/w/shop-5");
        assert_eq!(review_target(Some(&pull("open", "yes")), tree), (Some(57), None));
        // A pull request that is merged or closed is not what is reviewed next.
        let work = (None, Some("/w/shop-5".to_string()));
        assert_eq!(review_target(Some(&pull("merged", "unknown")), tree), work);
        assert_eq!(review_target(Some(&pull("closed", "unknown")), tree), work);
        assert_eq!(review_target(Some(&After::default()), tree), work);
        // An older engine says nothing of the work: the worktree is known all the same.
        assert_eq!(review_target(None, tree), work);
        assert_eq!(review_target(None, None), (None, None));
        assert_eq!(review_target(None, Some("")), (None, None));
    }

    fn pull(state: &str, mergeable: &str) -> After {
        After {
            pull_request: Some(AfterPull {
                number: 57,
                url: "https://github.com/example/shop-mono/pull/57".into(),
                state: state.into(),
                mergeable: mergeable.into(),
                checked_at: 5,
            }),
            ..Default::default()
        }
    }

    fn conflicts(base: &str, files: &[&str]) -> After {
        After {
            base: base.into(),
            conflicts: Some(AfterConflicts {
                checked_at: 5,
                files: files.iter().map(|f| f.to_string()).collect(),
            }),
            ..Default::default()
        }
    }

    fn finding(file: &str, line: i64, end_line: i64, title: &str, state: &str) -> Finding {
        Finding {
            file: file.into(),
            line,
            end_line,
            title: title.into(),
            state: state.into(),
            ..Default::default()
        }
    }

    #[test]
    fn an_engine_that_says_nothing_leaves_lines_that_only_lead_somewhere() {
        assert_eq!(changes_line(None), "Show what changed");
        assert_eq!(flame_line(None, 0), "Open the flame graph");
        assert_eq!(pull_line(None), "Create it under Changes");
        assert_eq!(review_line(None), "Start a review");
    }

    #[test]
    fn nothing_known_yet_is_said_plainly() {
        let nothing = After::default();
        assert_eq!(changes_line(Some(&nothing)), "No changes found");
        assert_eq!(flame_line(Some(&nothing), 0), "No recording yet");
        assert_eq!(pull_line(Some(&nothing)), "Create it under Changes");
        assert_eq!(review_line(Some(&nothing)), "Start a review");
        assert_eq!(conflicts_line(&nothing), None);
    }

    #[test]
    fn the_changes_are_files_and_lines() {
        let changed = |files, added, removed| After {
            changes: Some(AfterChanges { files, added, removed }),
            ..Default::default()
        };
        assert_eq!(changes_line(Some(&changed(6, 148, 31))), "6 files · +148 \u{2212}31");
        assert_eq!(changes_line(Some(&changed(1, 2, 0))), "1 file · +2 \u{2212}0");
        assert_eq!(changes_line(Some(&changed(12, 1480, 3))), "12 files · +1,480 \u{2212}3");
        assert_eq!(changes_line(Some(&changed(0, 0, 0))), "No changes yet");
    }

    #[test]
    fn the_newest_recording_is_named_with_its_day() {
        let recorded = |name: &str| After {
            profile: Some(AfterProfile {
                id: "88e2545f77f5e4f7".into(),
                name: name.into(),
                recorded_at: 1_797_776_584,
            }),
            ..Default::default()
        };
        let now = 1_797_776_584 + 40 * 86_400;
        let when = when_short(1_797_776_584, now);
        assert_eq!(
            flame_line(Some(&recorded("Nightly batch")), now),
            format!("Nightly batch · {when}")
        );
        assert_eq!(flame_line(Some(&recorded(" ")), now), format!("Recorded {when}"));
    }

    #[test]
    fn a_pull_request_says_its_number_its_state_and_whether_it_merges() {
        assert_eq!(pull_line(Some(&pull("open", "no"))), "#57 · open · has conflicts");
        assert_eq!(pull_line(Some(&pull("open", "yes"))), "#57 · open · can be merged");
        assert_eq!(pull_line(Some(&pull("open", "unknown"))), "#57 · open");
        // Merged or closed: whether it could be merged is no question any more.
        assert_eq!(pull_line(Some(&pull("merged", "unknown"))), "#57 · merged");
        assert_eq!(pull_line(Some(&pull("closed", "no"))), "#57 · closed");
    }

    #[test]
    fn a_review_says_how_it_stands_and_what_it_found() {
        let review = |state: &str, findings| After {
            review: Some(AfterReview {
                id: "rev4".into(),
                state: state.into(),
                findings,
                made_at: 5,
            }),
            ..Default::default()
        };
        assert_eq!(review_line(Some(&review("idle", 3))), "3 findings");
        assert_eq!(review_line(Some(&review("idle", 1))), "1 finding");
        assert_eq!(review_line(Some(&review("idle", 0))), "No findings");
        assert_eq!(review_line(Some(&review("running", 2))), "Running");
        assert_eq!(review_line(Some(&review("failed", 0))), "Failed");
        assert_eq!(
            review_line(Some(&review("failed", 2))),
            "2 findings",
            "what it found before it failed"
        );
        assert_eq!(review_line(Some(&review("stopped", 0))), "Stopped");
    }

    #[test]
    fn the_conflict_line_names_the_base_and_the_files() {
        let two = conflicts(
            "main",
            &["apps/web/src/account/orders.tsx", "packages/ui/src/badge.tsx"],
        );
        assert_eq!(
            conflicts_line(&two).as_deref(),
            Some("2 files conflict with main: orders.tsx, badge.tsx")
        );
        let one = conflicts("", &["src/a.rs"]);
        assert_eq!(
            conflicts_line(&one).as_deref(),
            Some("1 file conflicts with the base branch: a.rs")
        );
        let many = conflicts("main", &["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"]);
        assert_eq!(
            conflicts_line(&many).as_deref(),
            Some("5 files conflict with main: a.rs, b.rs, c.rs, 2 more")
        );
        // Checked and clean: no line.
        assert_eq!(conflicts_line(&conflicts("main", &[])), None);
        // The tooltip has what the line leaves out: the whole paths, and every file.
        assert_eq!(
            conflicts_paths(&two).as_deref(),
            Some("apps/web/src/account/orders.tsx\npackages/ui/src/badge.tsx")
        );
        assert_eq!(conflicts_paths(&many).as_deref(), Some("a.rs\nb.rs\nc.rs\nd.rs\ne.rs"));
        assert_eq!(conflicts_paths(&conflicts("main", &[])), None);
    }

    #[test]
    fn the_text_about_conflicts_names_the_base_and_every_file() {
        let files = [
            "apps/web/src/account/orders.tsx".to_string(),
            "packages/ui/src/badge.tsx".to_string(),
        ];
        assert_eq!(
            conflicts_text("main", &files),
            "This branch does not merge into main as it is. These files conflict:\n\
             - apps/web/src/account/orders.tsx\n\
             - packages/ui/src/badge.tsx\n\n\
             Merge main into this branch, resolve the conflicts so that both changes keep working, and run the \
             tests. Do not push."
        );
        let unknown = conflicts_text(" ", &files[..1]);
        assert!(unknown.starts_with("This branch does not merge into the base branch as it is."));
        assert!(unknown.contains("\n- apps/web/src/account/orders.tsx\n\nMerge the base branch into this branch"));
        // All of many files are named: the model needs every one.
        let many: Vec<String> = (0..12).map(|i| format!("src/f{i}.rs")).collect();
        assert_eq!(conflicts_text("main", &many).matches("\n- src/f").count(), 12);
    }

    #[test]
    fn the_text_about_findings_names_each_with_its_file_and_line() {
        let findings = [
            finding(
                "apps/web/src/account/order_state.tsx",
                18,
                18,
                "A returned order is shown as sent",
                "open",
            ),
            finding(
                "packages/ui/src/badge.tsx",
                31,
                36,
                "The badge changes its colour",
                "accepted",
            ),
            finding("docs/notes.md", 4, 4, "A typo", "dismissed"),
            finding(
                "apps/web/test/account.orders.test.tsx",
                0,
                0,
                " No test for an order without a state ",
                "open",
            ),
            finding("", 0, 0, "The change has no note in the changelog", ""),
        ];
        assert_eq!(
            findings_text(&findings).as_deref(),
            Some(
                "The review found 4 things:\n\
                 1. apps/web/src/account/order_state.tsx:18 A returned order is shown as sent\n\
                 2. packages/ui/src/badge.tsx:31-36 The badge changes its colour\n\
                 3. apps/web/test/account.orders.test.tsx No test for an order without a state\n\
                 4. The change has no note in the changelog\n\n\
                 Fix those that are right and run the tests. Say which ones you leave, and why. Do not push."
            )
        );
        let one = findings_text(&findings[..1]).unwrap();
        assert!(one.starts_with("The review found 1 thing:\n1. apps/web/"));
    }

    #[test]
    fn findings_that_were_all_dismissed_give_no_text() {
        assert_eq!(findings_text(&[]), None);
        assert_eq!(findings_text(&[finding("a.rs", 1, 1, "Nothing", "dismissed")]), None);
    }
}
