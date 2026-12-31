//! What a click on the page of a branch does in the engine, and what is said when it is over.
//!
//! A [`Step`] can be about several repositories: each is a call of its own, one after the other,
//! and what one of them refuses does not hold up the next. [`Outcome`] tells what was done and
//! what was not: nobody has to guess which of two repositories was sent.

use crate::api::team::Workspace;
use crate::api::workspace::{LeftOut, Sent, Settled, Whose};
use crate::api::{ApiError, Client};
use crate::ui::team::branches::words::sentence;
use crate::ui::team::calls;
use crate::ui::team::words::files;

/// A repository, by its id and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Makes the own copy: a folder of this computer.
    Copy(Vec<Repo>),
    /// Removes the own copy. The engine keeps it while something in it is nowhere else.
    RemoveCopy(Vec<Repo>),
    /// Removes the folder of a member's agent from this computer, in the same way. `name`:
    /// "Tomo's agent".
    RemoveGuest {
        repos: Vec<Repo>,
        member: String,
        name: String,
    },
    /// Sends what is new in the own copy, or in that of an agent.
    Send {
        repos: Vec<Repo>,
        whose: Whose,
    },
    /// Gives up what the own agent left in its copy.
    Undo(Vec<Repo>),
    StopAgent,
    /// Begins to fix the lines that two changed.
    Fix(Repo),
    /// Takes that back.
    StopFixing(Repo),
    /// Ends it. `looked`: files without marks the person looked at.
    Fixed {
        repo: Repo,
        looked: Vec<String>,
    },
    Add(Repo),
    Close,
    Reopen,
    /// New commits go to the pull request this computer opened.
    Push(Repo),
}

impl Step {
    /// The id of the repository in which this step fixes lines two changed.
    pub fn fixes(&self) -> Option<&str> {
        match self {
            Self::Fix(repo) | Self::StopFixing(repo) | Self::Fixed { repo, .. } => Some(&repo.id),
            _ => None,
        }
    }

    /// What is said while it is on its way; `count`: how many files are sent.
    pub fn working(&self, count: i64) -> String {
        let words = match self {
            Self::Send { .. } if count > 0 => return format!("Sending {}…", files(count)),
            Self::Copy(_) => "Making your copy…",
            Self::RemoveCopy(_) => "Removing your copy…",
            Self::RemoveGuest { .. } => "Removing the folder…",
            Self::Send { .. } => "Sending…",
            Self::Undo(_) => "Undoing…",
            Self::StopAgent => "Stopping…",
            Self::Fix(_) => "Putting both changes into the files…",
            Self::StopFixing(_) => "Putting the files back…",
            Self::Fixed { .. } => "Looking for marks…",
            Self::Add(_) => "Adding the repository…",
            Self::Close => "Closing…",
            Self::Reopen => "Reopening…",
            Self::Push(_) => "Pushing…",
        };
        words.into()
    }
}

/// What came of a step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    /// What was done, in sentences.
    pub done: Vec<String>,
    /// Files that stay here, or that still have to be looked at.
    pub left: Vec<String>,
    /// What was not done, and why.
    pub refused: Vec<String>,
    /// The workspace as it is now, when the engine told it.
    pub workspace: Option<Workspace>,
    /// How far the fixing of a repository is.
    pub settled: Option<Settled>,
}

/// Does a step, and waits for its end: run it on the background executor.
pub fn run(client: &Client, workspace: &str, branch: &str, step: &Step) -> Outcome {
    let whole = |answer: Result<Workspace, ApiError>| match answer {
        Ok(workspace) => Outcome {
            workspace: Some(workspace),
            ..Default::default()
        },
        Err(error) => Outcome::refused(error.to_string()),
    };
    match step {
        Step::Copy(repos) => {
            let copy = |repo: &Repo| {
                let made = calls::make_copy(client, workspace, branch, &repo.id)?;
                Ok(made.notice.filter(|notice| !notice.trim().is_empty()))
            };
            each(repos, copy)
        }
        Step::RemoveCopy(repos) => {
            let mut outcome = Outcome::default();
            for repo in repos {
                if let Err(why) = calls::remove_copy(client, workspace, branch, &repo.id, &Whose::Mine) {
                    outcome.refused.push(stays(&repo.name, &why.to_string()));
                }
            }
            outcome
        }
        Step::RemoveGuest { repos, member, name } => {
            let whose = Whose::Guest(member.clone());
            let mut outcome = Outcome::default();
            for repo in repos {
                if let Err(why) = calls::remove_copy(client, workspace, branch, &repo.id, &whose) {
                    outcome.refused.push(guest_stays(name, &repo.name, &why.to_string()));
                }
            }
            outcome
        }
        Step::Undo(repos) => undone(repos, |repo| calls::undo_changes(client, workspace, branch, &repo.id)),
        Step::Send { repos, whose } => {
            let send = |repo: &Repo| calls::send_changes(client, workspace, branch, &repo.id, whose);
            sent(
                repos
                    .iter()
                    .map(|repo| (repo.name.as_str(), send(repo).map_err(|e| e.to_string())))
                    .collect(),
            )
        }
        Step::StopAgent => whole(calls::stop_agent(client, workspace)),
        // The page names the files with marks from now on.
        Step::Fix(repo) => Outcome {
            left: Vec::new(),
            ..settled(calls::settle(client, workspace, branch, &repo.id, "start", &[]))
        },
        Step::StopFixing(repo) => settled(calls::settle(client, workspace, branch, &repo.id, "stop", &[])),
        Step::Fixed { repo, looked } => settled(calls::settle(client, workspace, branch, &repo.id, "done", looked)),
        Step::Add(repo) => whole(calls::add_to_branch(
            client,
            workspace,
            branch,
            std::slice::from_ref(&repo.id),
        )),
        Step::Close => whole(calls::close_branch(client, workspace, branch)),
        Step::Reopen => whole(calls::reopen_branch(client, workspace, branch)),
        Step::Push(repo) => whole(calls::push_branch(client, workspace, branch, &repo.id)),
    }
}

impl Outcome {
    fn refused(why: String) -> Self {
        Self {
            refused: vec![alone(&why)],
            ..Default::default()
        }
    }
}

/// Does something in one repository after the other. With more than one a refusal names its own.
fn each(repos: &[Repo], act: impl Fn(&Repo) -> Result<Option<String>, ApiError>) -> Outcome {
    let mut outcome = Outcome::default();
    for repo in repos {
        match act(repo) {
            Ok(said) => outcome.done.extend(said),
            Err(why) => outcome.refused.push(named(repos.len(), &repo.name, &why.to_string())),
        }
    }
    outcome
}

/// What came of giving up what the own agent left. The page shows the workspace as it is then at
/// once: what stays in the folder all the same is in a line of its own there.
fn undone(repos: &[Repo], undo: impl Fn(&Repo) -> Result<Workspace, ApiError>) -> Outcome {
    let now = std::cell::RefCell::new(None);
    let outcome = each(repos, |repo| {
        *now.borrow_mut() = Some(undo(repo)?);
        Ok(None)
    });
    Outcome {
        workspace: now.into_inner(),
        ..outcome
    }
}

fn named(of: usize, repo: &str, why: &str) -> String {
    match of {
        0 | 1 => alone(why),
        _ => format!("{repo}: {}", sentence(why)),
    }
}

/// A refusal of the engine that stands alone in its line: some begin with a small letter.
fn alone(why: &str) -> String {
    let why = sentence(why);
    let mut letters = why.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => why,
    }
}

/// The copy of a repository was not removed: something in it is nowhere else.
fn stays(repo: &str, why: &str) -> String {
    format!("Your copy of {repo} stays. {}", alone(why))
}

/// The same for the folder of a member's agent.
fn guest_stays(name: &str, repo: &str, why: &str) -> String {
    format!("The folder of {name} for {repo} stays. {}", alone(why))
}

/// What came of sending, over all repositories: how many files went, those that did not with the
/// reason for each, and the repositories that refused all of it.
pub fn sent(answers: Vec<(&str, Result<Sent, String>)>) -> Outcome {
    let of = answers.len();
    let mut outcome = Outcome::default();
    let (mut count, mut left_out, mut went) = (0, Vec::new(), false);
    for (repo, answer) in answers {
        match answer {
            Ok(answer) => {
                count += answer.files.max(0);
                went |= answer.commit.is_some();
                left_out.extend(answer.left_out);
            }
            Err(why) => outcome.refused.push(named(of, repo, &why)),
        }
    }
    if went {
        outcome.done.push(match count {
            // Only commits a person made with git were still to go.
            0 => "Sent.".into(),
            n => format!("Sent {}.", files(n)),
        });
    } else if outcome.refused.is_empty() && left_out.is_empty() {
        outcome.done.push("There was nothing to send.".into());
    }
    if !left_out.is_empty() {
        // They stay in the folder, and nobody else would know.
        outcome.left.push(not_sent(&left_out));
    }
    outcome
}

/// "Not sent: .env (looks like a secret), demo.mov (over 10 MB)."
fn not_sent(left_out: &[LeftOut]) -> String {
    let file = |file: &LeftOut| match file.why.trim() {
        "" => file.path.clone(),
        why => format!("{} ({why})", file.path),
    };
    format!(
        "Not sent: {}.",
        left_out.iter().map(file).collect::<Vec<_>>().join(", ")
    )
}

/// Why a fix is not over: the files that have marks, and those a person has to look at.
fn still(answer: &Settled) -> Vec<String> {
    if answer.state != "fixing" {
        return Vec::new();
    }
    // An end that was refused names the files to look at beside those that have marks.
    let marks = answer.marked.iter().filter(|file| !answer.choose.contains(file));
    let marked: Vec<&str> = marks.map(String::as_str).collect();
    let marked = (!marked.is_empty()).then(|| format!("Not done yet. Still marked: {}", marked.join(", ")));
    let looks =
        (!answer.choose.is_empty()).then(|| "Not done yet. Look at the files without marks and tick them.".to_string());
    marked.into_iter().chain(looks).collect()
}

/// What came of a step that fixes the lines two changed.
fn settled(answer: Result<Settled, ApiError>) -> Outcome {
    match answer {
        Err(why) => Outcome::refused(why.to_string()),
        Ok(answer) => Outcome {
            done: match answer.state.as_str() {
                "done" => vec!["Your changes fit now and go into the branch.".into()],
                "stopped" => vec!["The files are as they were before.".into()],
                _ => Vec::new(),
            },
            left: still(&answer),
            settled: Some(answer),
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn went(files: i64, left_out: &[(&str, &str)]) -> Result<Sent, String> {
        let file = |(path, why): &(&str, &str)| LeftOut {
            path: (*path).into(),
            why: (*why).into(),
        };
        Ok(Sent {
            commit: (files > 0).then(|| "9e1c".into()),
            files,
            left_out: left_out.iter().map(file).collect(),
        })
    }

    #[test]
    fn the_files_that_were_not_sent_are_named_with_the_reason() {
        let left = [(".env", "looks like a secret"), ("demo.mov", "over 10 MB")];
        let outcome = sent(vec![("web", went(2, &left))]);
        assert_eq!(outcome.done, ["Sent 2 files."]);
        assert_eq!(
            outcome.left,
            ["Not sent: .env (looks like a secret), demo.mov (over 10 MB)."]
        );
        // Nothing but such files: "nothing to send" would not be true.
        let outcome = sent(vec![("web", went(0, &left[..1]))]);
        assert!(outcome.done.is_empty());
        assert_eq!(outcome.left, ["Not sent: .env (looks like a secret)."]);
        assert_eq!(sent(vec![("web", went(0, &[]))]).done, ["There was nothing to send."]);
    }

    #[test]
    fn one_repository_that_refuses_does_not_hide_what_the_other_sent() {
        let refused = || Err("Nobody is online who can take it.".to_string());
        let outcome = sent(vec![("web", went(1, &[])), ("api", refused())]);
        assert_eq!(outcome.done, ["Sent 1 file."]);
        assert_eq!(outcome.refused, ["api: Nobody is online who can take it."]);
        // Alone it needs no name, and nothing is said to be sent.
        let outcome = sent(vec![("api", refused())]);
        assert!(outcome.done.is_empty());
        assert_eq!(outcome.refused, ["Nobody is online who can take it."]);
        // The marks of code in a sentence of the engine are not for the page.
        let marks = Err("The file has marks: run `git status`.".to_string());
        assert_eq!(
            sent(vec![("api", marks)]).refused,
            ["The file has marks: run git status."]
        );
    }

    #[test]
    fn a_copy_that_was_not_removed_says_first_that_it_stays() {
        // Some refusals of the engine begin with a small letter and have no full stop.
        let why = "the copy has changes that are not committed: .env";
        assert_eq!(
            stays("web", why),
            "Your copy of web stays. The copy has changes that are not committed: .env."
        );
        assert_eq!(
            named(1, "web", why),
            "The copy has changes that are not committed: .env."
        );
        assert_eq!(
            named(2, "web", why),
            "web: the copy has changes that are not committed: .env."
        );
        assert_eq!(Outcome::refused("not now".into()).refused, ["Not now."]);
    }

    #[test]
    fn every_repository_is_tried() {
        let repos = ["web", "api", "docs"].map(|name| Repo {
            id: format!("r_{name}"),
            name: name.into(),
        });
        let outcome = each(&repos, |repo| match repo.name.as_str() {
            "web" => Err(ApiError::Decode("no".into())),
            "api" => Ok(Some("node_modules is not in the copy.".into())),
            _ => Ok(None),
        });
        assert_eq!(outcome.done, ["node_modules is not in the copy."]);
        assert_eq!(outcome.refused.len(), 1);
        assert!(outcome.refused[0].starts_with("web: "));
    }

    #[test]
    fn after_an_undo_the_page_shows_the_workspace_as_it_is_then() {
        let repos = ["web", "api"].map(|name| Repo {
            id: format!("r_{name}"),
            name: name.into(),
        });
        let now = |repo: &Repo| Workspace {
            id: repo.id.clone(),
            ..Default::default()
        };
        // The last answer is the newest: what stays in both folders stands in it.
        let outcome = undone(&repos, |repo| Ok(now(repo)));
        assert_eq!(outcome.workspace.unwrap().id, "r_api");
        assert!(outcome.done.is_empty() && outcome.refused.is_empty());
        // One that refuses is named, and what the other did still shows.
        let outcome = undone(&repos, |repo| match repo.name.as_str() {
            "web" => Ok(now(repo)),
            _ => Err(ApiError::Decode("no".into())),
        });
        assert_eq!(outcome.workspace.unwrap().id, "r_web");
        assert!(outcome.refused[0].starts_with("api: "));
    }

    #[test]
    fn a_fix_says_when_it_is_over() {
        let answer = |state: &str| Settled {
            state: state.into(),
            marked: vec!["src/login.tsx".into()],
            ..Default::default()
        };
        assert!(settled(Ok(answer("done"))).done[0].contains("go into the branch"));
        assert!(settled(Ok(answer("stopped"))).done[0].contains("as they were before"));
        let still = settled(Ok(answer("fixing")));
        assert!(still.done.is_empty());
        assert_eq!(still.left, ["Not done yet. Still marked: src/login.tsx"]);
        assert!(settled(Ok(answer("done"))).left.is_empty());
        // A picture has no marks: it is looked at, and ticked.
        let picture = Settled {
            state: "fixing".into(),
            marked: vec!["logo.png".into()],
            choose: vec!["logo.png".into()],
            ..Default::default()
        };
        assert_eq!(
            settled(Ok(picture)).left,
            ["Not done yet. Look at the files without marks and tick them."]
        );
    }
}
