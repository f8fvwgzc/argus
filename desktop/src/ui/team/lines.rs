//! The lines under the strip of a workspace that are about its agents and branches: everybody's
//! agents are paused, the own changes do not fit with what others sent, files in the folder of
//! the own agent were never sent. Each says what is, and has the button that goes on.

use gpui::{AnyElement, App, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, div};
use gpui_component::Disableable as _;
use gpui_component::button::Button;

use super::agent_words::person;
use super::branches::words as branch_words;
use super::calls;
use super::data::{PAUSE, TeamData};
use super::ready_card::and;
use super::words::{Local, files, moment};
use crate::api::team::{Workspace, unix_of};
use crate::api::workspace::{Branch, Of, Whose, waits};
use crate::theme::{self, Palette};
use crate::ui::overlay::{ButtonHeights as _, Question};
use crate::ui::widgets::{self, Tone};

/// "Saraa paused all agents at 14:02. Running ones finish, no new one starts."
pub fn paused(workspace: &Workspace, now: i64, local: Local) -> Option<String> {
    let paused = workspace.agents_paused.as_ref()?;
    let who = match workspace.own().is_some_and(|me| me.id == paused.by) {
        true => "You",
        false => person(&paused.name),
    };
    let at = unix_of(&paused.at).and_then(|at| moment(at, now, local));
    let at = at.map(|at| format!(" {at}")).unwrap_or_default();
    Some(format!(
        "{who} paused all agents{at}. Running ones finish, no new one starts."
    ))
}

/// The branches where changes do not fit that this person has to fix, what to say about each, and
/// whose changes the page shows: the own ones, or those a member's agent made on this computer.
pub fn conflicts(workspace: &Workspace) -> Vec<(String, Of, String)> {
    let line = |branch: &Branch| {
        let mine = branch.repos.iter().filter_map(|repo| {
            let own = repo.conflicts.iter().filter(|c| c.mine && !c.by_agent);
            let count = own.map(|c| c.files.len() as i64).sum::<i64>();
            (count > 0).then(|| format!("{} in {}", files(count), workspace.repo_name(&repo.repo)))
        });
        let places: Vec<String> = mine.collect();
        let (whose, of) = branch_words::mine_to_fix(workspace, branch);
        let text = format!(
            "{whose} in #{} do not fit with what others sent: {}.",
            branch.name,
            and(&places)
        );
        (!places.is_empty()).then(|| (branch.id.clone(), of, text))
    };
    workspace.open_branches().filter_map(line).collect()
}

/// Files in the folder of the own agent that were never sent, while a post waits for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsent {
    pub branch: String,
    pub name: String,
    /// The repositories whose folder has such files.
    pub repos: Vec<String>,
}

impl Unsent {
    pub fn words(&self) -> String {
        format!(
            "Your agent waits: its folder of #{} has changes that were not sent.",
            self.name
        )
    }
}

pub fn unsent(workspace: &Workspace) -> Vec<Unsent> {
    let mut found: Vec<Unsent> = Vec::new();
    for waiting in workspace.my_agent().waiting.iter().filter(|w| w.code == waits::HELD) {
        let Some(branch) = waiting.branch.as_deref().and_then(|id| workspace.branch(id)) else {
            continue;
        };
        let has = |repo: &&crate::api::workspace::BranchRepo| repo.agent_copy.as_ref().is_some_and(|c| c.files > 0);
        let repos: Vec<String> = branch.repos.iter().filter(has).map(|repo| repo.repo.clone()).collect();
        if !repos.is_empty() && found.iter().all(|known| known.branch != branch.id) {
            found.push(Unsent {
                branch: branch.id.clone(),
                name: branch.name.clone(),
                repos,
            });
        }
    }
    found
}

fn line(text: impl Into<SharedString>, buttons: Vec<Button>, p: &Palette) -> AnyElement {
    widgets::banner(Tone::Warn, p)
        .child(div().flex_1().min_w_0().text_size(theme::CAPTION).child(text.into()))
        .children(buttons.into_iter().map(|button| div().flex_none().child(button)))
        .into_any_element()
}

fn button(id: impl Into<SharedString>, label: &'static str) -> Button {
    Button::new(id.into())
        .label(label)
        .dense()
        .rounded(theme::RADIUS_BUTTON)
}

/// The lines of a workspace, in the order in which they matter.
pub fn lines(data: &Entity<TeamData>, workspace: &Workspace, p: &Palette, cx: &App) -> Vec<AnyElement> {
    let mut lines = Vec::new();
    let id = workspace.id.clone();
    let local = |at: i64| widgets::local_time(at as f64);
    if let Some(text) = paused(workspace, widgets::unix_now(), &local) {
        let (data, id) = (data.clone(), id.clone());
        let busy = data.read(cx).is_busy(PAUSE);
        let go_on = workspace.takes_part().then(|| {
            button("team-agents-go-on", "Let them work")
                .loading(busy)
                .on_click(move |_, _, cx| data.update(cx, |data, cx| data.pause_agents(&id, false, cx)))
        });
        lines.push(line(text, go_on.into_iter().collect(), p));
    }
    // The page of that branch says it itself, with what can be done about it.
    let open = data.read(cx).app_state().read(cx).place.open_branch().map(String::from);
    for (branch, of, text) in conflicts(workspace) {
        if open.as_ref() == Some(&branch) {
            continue;
        }
        let (state, id) = (data.read(cx).app_state().clone(), id.clone());
        let show = button(format!("team-conflict-{branch}"), "Show").on_click(move |_, _, cx| {
            state.update(cx, |state, cx| state.open_branch(&id, &branch, of.clone(), cx));
        });
        lines.push(line(text, vec![show], p));
    }
    for held in unsent(workspace) {
        let key = format!("unsent {}", held.branch);
        let busy = data.read(cx).is_busy(&key);
        let send = {
            let (data, id, held, key) = (data.clone(), id.clone(), held.clone(), key.clone());
            button(format!("team-unsent-send-{}", held.branch), "Send them")
                .loading(busy)
                .on_click(move |_, _, cx| {
                    let (id, held) = (id.clone(), held.clone());
                    data.update(cx, |data, cx| {
                        data.send_of_agent(key.clone(), id, held.branch, held.repos, cx)
                    });
                })
        };
        let undo = {
            let (data, id, held, key) = (data.clone(), id.clone(), held.clone(), key.clone());
            button(format!("team-unsent-undo-{}", held.branch), "Undo them…")
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let (data, id, held, key) = (data.clone(), id.clone(), held.clone(), key.clone());
                    Question::new("Undo the changes of your agent?")
                        .about(format!("#{}", held.name))
                        .text(UNDO_TEXT)
                        .deletes("Undo the changes")
                        .ask(window, cx, move |_, cx| {
                            let (id, held) = (id.clone(), held.clone());
                            data.update(cx, |data, cx| {
                                data.undo_of_agent(key.clone(), id, held.branch, held.repos, cx)
                            });
                        });
                })
        };
        lines.push(line(held.words(), vec![send, undo], p));
    }
    lines
}

/// What is said when the changes of the own agent were undone: the files that stay all the same.
fn after_undo(workspace: &Workspace, branch: &str) -> Option<String> {
    let branch = workspace.branch(branch)?;
    branch_words::stay_words(&branch_words::stays(workspace, branch, true), true)
}

/// What undoing means: only the folder of the agent, never the own one.
const UNDO_TEXT: &str = "The files in the folder of your agent go back to what the branch has. Your own folder stays \
                         as it is. This cannot be taken back.";

impl TeamData {
    /// Sends what the folder of the own agent has, in some repositories of a branch.
    fn send_of_agent(
        &mut self,
        key: String,
        workspace: String,
        branch: String,
        repos: Vec<String>,
        cx: &mut gpui::Context<Self>,
    ) {
        self.act(
            key,
            move |client| {
                let mut left = 0;
                for repo in &repos {
                    left += calls::send_changes(client, &workspace, &branch, repo, &Whose::MyAgent)?
                        .left_out
                        .len();
                }
                Ok(left.into())
            },
            |left| match left.as_i64().unwrap_or(0) {
                0 => None,
                left => Some(format!("{} were not sent: open the branch to see why.", files(left)).into()),
            },
            cx,
        );
    }

    fn undo_of_agent(
        &mut self,
        key: String,
        workspace: String,
        branch: String,
        repos: Vec<String>,
        cx: &mut gpui::Context<Self>,
    ) {
        self.act(
            key,
            move |client| {
                let mut now = Workspace::default();
                for repo in &repos {
                    now = calls::undo_changes(client, &workspace, &branch, repo)?;
                }
                Ok(after_undo(&now, &branch).into())
            },
            |said| said.as_str().map(|text| text.to_string().into()),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::Member;
    use crate::api::workspace::{
        BranchRepo, Conflict, GuestCopy, LeftOut, MyAgent, Paused, Repo, Waiting, WorkCopy, branch, copy,
    };

    fn shop(repos: Vec<BranchRepo>) -> Workspace {
        Workspace {
            members: vec![Member {
                id: "bat".into(),
                me: true,
                ..Default::default()
            }],
            repos: vec![Repo {
                id: "r_web".into(),
                name: "web".into(),
                ..Default::default()
            }],
            branches: vec![Branch {
                id: "b_1".into(),
                name: "fix-login".into(),
                state: branch::OPEN.into(),
                repos,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn who_paused_the_agents_is_said() {
        let mut shop = shop(Vec::new());
        assert_eq!(paused(&shop, 0, &|_| None), None);
        shop.agents_paused = Some(Paused {
            by: "saraa".into(),
            name: "Saraa".into(),
            ..Default::default()
        });
        assert_eq!(
            paused(&shop, 0, &|_| None).unwrap(),
            "Saraa paused all agents. Running ones finish, no new one starts."
        );
        shop.agents_paused.as_mut().unwrap().by = "bat".into();
        assert!(paused(&shop, 0, &|_| None).unwrap().starts_with("You paused"));
    }

    #[test]
    fn only_a_conflict_that_waits_for_this_person_is_told() {
        let conflict = |mine: bool, by_agent: bool| Conflict {
            mine,
            by_agent,
            files: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        let with = |conflict: Conflict| {
            conflicts(&shop(vec![BranchRepo {
                repo: "r_web".into(),
                conflicts: vec![conflict],
                ..Default::default()
            }]))
        };
        assert_eq!(
            with(conflict(true, false)),
            [(
                "b_1".to_string(),
                Of::Mine,
                "Your changes in #fix-login do not fit with what others sent: 2 files in web.".to_string()
            )]
        );
        // What the agent of a member made on this computer is not called the person's own, and the
        // page opens at the folder it is in.
        let guest = |name: &str| GuestCopy {
            member: "tomo".into(),
            name: name.into(),
            on: "bat".into(),
            state: copy::FIXING.into(),
            ..Default::default()
        };
        let left = |from_name: Option<&str>, name: &str| {
            let mut shop = shop(vec![BranchRepo {
                repo: "r_web".into(),
                conflicts: vec![Conflict {
                    from_name: from_name.map(String::from),
                    ..conflict(true, false)
                }],
                guests: vec![guest(name)],
                ..Default::default()
            }]);
            shop.me = "bat".into();
            conflicts(&shop).remove(0)
        };
        let of = Of::GuestOf("tomo".into());
        assert_eq!(
            left(Some("Tomo"), "Tomo"),
            (
                "b_1".to_string(),
                of.clone(),
                "The changes of Tomo's agent in #fix-login do not fit with what others sent: 2 files in web."
                    .to_string()
            )
        );
        // Tomo left, and the engine does not know the name any more.
        let (_, shown, text) = left(None, "");
        assert_eq!(shown, of);
        assert!(
            text.starts_with("The changes of the agent of an earlier member in #fix-login do not fit"),
            "{text}"
        );
        // The own agent fixes its own, and a teammate theirs.
        assert!(with(conflict(true, true)).is_empty());
        assert!(with(conflict(false, false)).is_empty());
    }

    #[test]
    fn files_that_an_agent_did_not_send_are_told_while_a_post_waits_for_them() {
        let copy = |files: i64| BranchRepo {
            repo: "r_web".into(),
            agent_copy: Some(WorkCopy {
                files,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut with = shop(vec![copy(2)]);
        assert!(unsent(&with).is_empty(), "nothing waits: the page of the branch has it");
        let waiting = |code: &str| Waiting {
            code: code.into(),
            branch: Some("b_1".into()),
            ..Default::default()
        };
        with.agent = Some(MyAgent {
            waiting: vec![waiting(waits::HELD), waiting(waits::HELD), waiting(waits::OLD)],
            ..Default::default()
        });
        let found = unsent(&with);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].repos, ["r_web"]);
        assert_eq!(
            found[0].words(),
            "Your agent waits: its folder of #fix-login has changes that were not sent."
        );
        with.branches[0].repos = vec![copy(0)];
        assert!(unsent(&with).is_empty());
    }

    #[test]
    fn a_file_that_stays_after_an_undo_is_named() {
        let left = |paths: &[&str]| BranchRepo {
            repo: "r_web".into(),
            agent_copy: Some(WorkCopy {
                stays: paths
                    .iter()
                    .map(|path| LeftOut {
                        path: (*path).into(),
                        why: String::new(),
                    })
                    .collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            after_undo(&shop(vec![left(&[".env"])]), "b_1").as_deref(),
            Some("1 file of your agent stays on this computer: .env")
        );
        assert_eq!(after_undo(&shop(vec![left(&[])]), "b_1"), None);
        assert_eq!(after_undo(&shop(Vec::new()), "b_gone"), None);
    }
}
