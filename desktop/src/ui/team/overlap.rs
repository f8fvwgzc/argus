//! The files of an issue that a teammate changes too: one quiet line on the issue's page.
//!
//! ```text
//!  ← Board   #12  shop-mono                              ● Plan ○ Work …
//!  ⚠ Bat changes 2 of these files on feat/x                             ›
//! ```
//!
//! While an open issue is on the screen and its project has a workspace, [`IssueOverlap`] asks
//! `GET team/workspaces/<id>/overlap?issue=<issue id>` every ten seconds. The engine
//! answers files once the issue has a worktree (the tracked files changed there); before that it answers none. When
//! the answer names files the page shows [`line`], which opens the branches of the workspace.
//! It is a line and never a dialog: nothing here stops a run or waits for an answer.
//!
//! A refusal, an engine without the team, and a workspace that is gone all show nothing: the
//! line is a hint, and Workspaces is where a failure of the link is said.

use std::collections::BTreeMap;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, div, px,
};
use gpui_component::h_flex;

use super::calls;
use super::data::TeamData;
use crate::api::team::Overlap;
use crate::state::{AppState, WorkspacePart};
use crate::theme::{self, Palette};
use crate::ui::icons;
use crate::ui::widgets::wide_tip;

/// How often the overlap of the open issue is asked for.
const EVERY: Duration = Duration::from_secs(10);
/// How many paths the tooltip lists.
const PATHS: usize = 8;

/// What the line says, and what its tooltip lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    /// The files, one a line, and where the others are read.
    pub tip: String,
    /// The workspace they are in: the line leads to it.
    pub workspace: String,
}

fn files(n: usize) -> &'static str {
    match n {
        1 => "1 of these files",
        _ => "of these files",
    }
}

/// The line for the files of an issue that teammates of `workspace` change too; `None`: there
/// are none.
pub fn notice(workspace: &str, overlaps: &[Overlap]) -> Option<Notice> {
    let overlaps: Vec<&Overlap> = overlaps.iter().filter(|o| !o.members.is_empty()).collect();
    let n = overlaps.len();
    if n == 0 {
        return None;
    }
    // Who, in the order they are named first, each with the branches they change the files on.
    let mut order: Vec<(&str, &str)> = Vec::new();
    let mut branches: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for member in overlaps.iter().flat_map(|o| &o.members) {
        if !order.iter().any(|(id, _)| *id == member.id) {
            order.push((&member.id, member.name.trim()));
        }
        let of = branches.entry(&member.id).or_default();
        if !member.branch.is_empty() && !of.contains(&member.branch.as_str()) {
            of.push(&member.branch);
        }
    }
    let name = |name: &str| match name {
        "" => "A teammate".to_string(),
        name => name.to_string(),
    };
    let count = match n {
        1 => files(1).to_string(),
        n => format!("{n} {}", files(n)),
    };
    let text = match order.as_slice() {
        [(id, who)] => match branches.get(id).map(Vec::as_slice) {
            Some([branch]) => format!("{} changes {count} on {branch}", name(who)),
            _ => format!("{} changes {count}", name(who)),
        },
        [(_, first), (_, second)] => format!("{} and {} change {count}", name(first), name(second)),
        [(_, first), rest @ ..] => format!("{} and {} more change {count}", name(first), rest.len()),
        [] => return None,
    };
    let mut tip: Vec<String> = overlaps.iter().take(PATHS).map(|o| o.path.clone()).collect();
    if n > PATHS {
        tip.push(format!("and {} more", n - PATHS));
    }
    tip.push("Workspaces > Branches shows who changes what.".into());
    Some(Notice {
        text,
        tip: tip.join("\n"),
        workspace: workspace.to_string(),
    })
}

/// Asks for the overlap of the issue that is on the screen, and holds the line for it.
pub struct IssueOverlap {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    /// The issue to ask about, with its project: set by the issue's page.
    issue: Option<(SharedString, String)>,
    /// The workspace and the issue the poll runs for.
    asked: Option<(String, SharedString)>,
    found: Option<Notice>,
    _poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl IssueOverlap {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            // The workspace of the project arrives, or is left.
            cx.observe(&data, |this, _, cx| this.follow(cx)),
        ];
        Self {
            state,
            data,
            issue: None,
            asked: None,
            found: None,
            _poll: None,
            _subscriptions: subscriptions,
        }
    }

    /// The issue whose page shows, with its project; `None`: no page of an issue that is still
    /// to be done.
    pub fn watch(&mut self, issue: Option<(SharedString, String)>, cx: &mut Context<Self>) {
        if self.issue != issue {
            self.issue = issue;
            self.follow(cx);
        }
    }

    /// The line for the issue, when there is something to say about it.
    pub fn notice(&self, issue: &str) -> Option<&Notice> {
        let (_, asked) = self.asked.as_ref()?;
        self.found.as_ref().filter(|_| asked.as_ref() == issue)
    }

    /// Asks while the issue is on the screen and its project has a workspace this computer is
    /// in; stops, and forgets what was found, when not.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let wanted = self.issue.clone().and_then(|(issue, project)| {
            let shown = self.state.read(cx).shows_issue().is_some_and(|open| *open == issue);
            let row = self.data.read(cx).row_of(&project)?;
            shown.then(|| (row.id.clone(), issue))
        });
        if wanted == self.asked {
            return;
        }
        self.asked = wanted.clone();
        if self.found.take().is_some() {
            cx.notify();
        }
        self._poll = wanted.map(|(workspace, issue)| {
            let state = self.state.clone();
            cx.spawn(async move |this, cx| {
                loop {
                    let (id, of) = (workspace.clone(), issue.clone());
                    let task = cx.update(|cx| state.read(cx).call(cx, move |client| calls::overlap(client, &id, &of)));
                    let found = match task.await {
                        Ok(answer) => notice(&workspace, &answer.overlaps),
                        Err(_) => None,
                    };
                    let alive = this.update(cx, |this, cx| {
                        // Only a change draws: a poll that says the same moves nothing.
                        if this.found != found {
                            this.found = found;
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                    cx.background_executor().timer(EVERY).await;
                }
            })
        });
    }
}

/// The line under the header of an issue's page. A click opens the branches of the workspace.
pub fn line(notice: &Notice, state: &Entity<AppState>, p: &Palette) -> AnyElement {
    let (state, workspace) = (state.clone(), notice.workspace.clone());
    let hover = p.hover;
    h_flex()
        .id("issue-overlap")
        .flex_none()
        .w_full()
        .h(px(28.))
        .px(theme::LG)
        .gap(theme::SM)
        .border_b_1()
        .border_color(p.hairline)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(icons::dense::alert().size(px(12.)).flex_none().text_color(p.warn))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(notice.text.clone()),
        )
        .child(
            icons::dense::chevron_right()
                .size(px(12.))
                .flex_none()
                .text_color(p.icon),
        )
        .tooltip(wide_tip(notice.tip.clone()))
        .on_click(move |_, _, cx| {
            let workspace = workspace.clone();
            state.update(cx, |state, cx| {
                state.open_workspace(workspace, WorkspacePart::Branches, cx)
            });
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::OverlapMember;

    fn notice(overlaps: &[Overlap]) -> Option<Notice> {
        super::notice("w_1", overlaps)
    }

    fn overlap(path: &str, members: &[(&str, &str, &str)]) -> Overlap {
        Overlap {
            path: path.into(),
            worktree: "/Users/dev/wt/cart-demo-12".into(),
            members: members
                .iter()
                .map(|(id, name, branch)| OverlapMember {
                    id: (*id).into(),
                    name: (*name).into(),
                    branch: (*branch).into(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn one_member_is_named_with_the_branch() {
        let found = notice(&[
            overlap("apps/api/src/charge.ts", &[("b", "Bat", "feat/x")]),
            overlap("apps/api/src/order.ts", &[("b", "Bat", "feat/x")]),
        ])
        .unwrap();
        assert_eq!(found.text, "Bat changes 2 of these files on feat/x");
        assert_eq!(
            found.tip,
            "apps/api/src/charge.ts\napps/api/src/order.ts\nWorkspaces > Branches shows who changes what."
        );
        assert_eq!(found.workspace, "w_1", "the line leads to the workspace it is about");
        let one = notice(&[overlap("a.ts", &[("b", "Bat", "feat/x")])]).unwrap();
        assert_eq!(one.text, "Bat changes 1 of these files on feat/x");
        // On two branches the line names none: the page of the branches does.
        let two = notice(&[
            overlap("a.ts", &[("b", "Bat", "feat/x")]),
            overlap("b.ts", &[("b", "Bat", "feat/y")]),
        ])
        .unwrap();
        assert_eq!(two.text, "Bat changes 2 of these files");
        let unnamed = notice(&[overlap("a.ts", &[("b", " ", "")])]).unwrap();
        assert_eq!(unnamed.text, "A teammate changes 1 of these files");
    }

    #[test]
    fn several_members_are_counted() {
        let two = notice(&[
            overlap("a.ts", &[("b", "Bat", "feat/x"), ("t", "Tomo", "fix/y")]),
            overlap("b.ts", &[("b", "Bat", "feat/x")]),
            overlap("c.ts", &[("t", "Tomo", "fix/y")]),
        ])
        .unwrap();
        assert_eq!(two.text, "Bat and Tomo change 3 of these files");
        let three = notice(&[overlap(
            "a.ts",
            &[("b", "Bat", "feat/x"), ("t", "Tomo", "fix/y"), ("s", "Saraa", "z")],
        )])
        .unwrap();
        assert_eq!(three.text, "Bat and 2 more change 1 of these files");
    }

    #[test]
    fn nothing_is_said_without_files_and_a_long_list_is_cut() {
        assert_eq!(notice(&[]), None);
        // A file nobody else changes is no overlap.
        assert_eq!(notice(&[overlap("a.ts", &[])]), None);
        let many: Vec<Overlap> = (0..11)
            .map(|n| overlap(&format!("src/f{n}.ts"), &[("b", "Bat", "feat/x")]))
            .collect();
        let found = notice(&many).unwrap();
        assert_eq!(found.text, "Bat changes 11 of these files on feat/x");
        let lines: Vec<&str> = found.tip.lines().collect();
        assert_eq!(lines.len(), PATHS + 2);
        assert_eq!(lines[PATHS], "and 3 more");
    }
}
