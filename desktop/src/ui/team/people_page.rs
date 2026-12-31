//! Workspaces > People: the members, their computers and what runs there, and what the admin
//! does with them.
//!
//! ```text
//!  People                                   [Pause all agents] [Invite]
//!  4 online
//!  My agent                                             (`agent_card.rs`)
//!  Members
//!  ┌────────────────────────────────────────────────────────────────────┐
//!  │ ● Bat (you)  @bat  Online                                    Admin │
//!  │   ⎇ argus/12-cart-totals · 3 files changed · shop-web-12           │
//!  │ ● Saraa  @saraa  Online          [Ask] [Participant ▾] [Remove]    │
//!  │   • agent works on #fix-login · 2 min · Codex                      │
//!  │   ⎇ feat/size-guide · 2 files changed · web  [Show changes]        │
//!  │ ○ Tomo  @tomo  Away · last seen 09:40        [Viewer ▾] [Remove]   │
//!  │   • Tomo's agent works here in #fix-login, 3 files  [Stop]         │
//!  └────────────────────────────────────────────────────────────────────┘
//!  A viewer reads. A participant also writes, asks agents and works in …
//! ```
//!
//! "Ask" writes the name of an agent into the message box; it is there for an agent that is on.
//! A role is changed by its select at once. "Remove" only opens the question; the member is cut
//! off after "Remove member". Somebody who is not the admin sees the same list without the
//! selects and without "Remove". What the engine refuses stands under the member it is about.
//! "Show changes" is there for a member who shows open changes: it opens them in the place of the
//! list (`worktree_page.rs`). An agent of a member who does not have the code can work on this
//! computer: it stands under its member with "Stop" ([`works_line`]).
//! Whoever points at a name reads the fingerprint of the computer behind it.

use std::collections::{BTreeMap, BTreeSet};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::DropdownMenu as _;
use gpui_component::{Disableable as _, h_flex, v_flex};

use super::agent_card::AgentCard;
use super::branches_page::quiet;
use super::core_cards::works_line;
use super::data::{PAUSE, TeamData};
use super::dialogs::refused;
use super::forms::ROLES;
use super::members::{FOR_ADMIN, FOR_OTHERS, REMOVE_TEXT, can_change, remove_title};
use super::worktree_page::{WorktreeView, shows_changes};
use super::{agent_words, calls, page, words};
use crate::api::team::{Member, MemberWorktree, Workspace, presence, unix_of};
use crate::state::{AppState, WorktreeOf};
use crate::theme::{self, Palette};
use crate::ui::overlay::{ButtonHeights as _, Question};
use crate::ui::widgets::{self, DotState, unix_now, wide_tip};
use crate::ui::{icons, parts};

/// How many worktrees of a member are listed; the others are counted.
const WORKTREES: usize = 4;

/// The dot of a member. `state`: what [`Workspace::presence_of`] says of the member.
pub fn dot_of(member: &Member, state: &str) -> DotState {
    match state {
        presence::ONLINE if !member.running.is_empty() => DotState::Working,
        presence::ONLINE => DotState::Up,
        presence::AWAY => DotState::Idle,
        _ => DotState::Unknown,
    }
}

/// What the dot of a member says. `state`: as for [`dot_of`].
pub fn presence_words(member: &Member, state: &str, now: i64) -> String {
    let seen = member.last_seen.as_deref().and_then(unix_of);
    match (state, seen) {
        (presence::LEFT, _) => "Left the workspace".into(),
        (presence::ONLINE, _) => "Online".into(),
        // This computer, while its link carries nothing: no teammate sees it.
        (presence::AWAY, _) if member.me => "Your teammates do not see this computer now".into(),
        (presence::AWAY, Some(at)) => format!("Away · last seen {}", widgets::when_short(at, now)),
        (presence::AWAY, None) => "Away".into(),
        _ => "Not seen yet".into(),
    }
}

/// The name of a member, with "(you)" behind the one of this computer.
pub fn name_of(member: &Member) -> SharedString {
    match member.me {
        true => format!("{} (you)", member.name).into(),
        false => member.name.clone().into(),
    }
}

/// The worktrees of a member's computer that the page lists, and how many more there are. First
/// those the member shows, however many: their changes can be opened nowhere else. Then those
/// with changes, then the others, each in the order of the engine.
pub fn worktrees_of(member: &Member) -> (Vec<&MemberWorktree>, usize) {
    // What a member who left worked on is not known any more.
    let mut listed: Vec<&MemberWorktree> = member.worktrees.iter().filter(|_| !member.left).collect();
    let is_shown = |worktree: &MemberWorktree| worktree.open && !member.me;
    let is_changed = |worktree: &MemberWorktree| worktree.dirty || words::changed_in(worktree) > 0;
    listed.sort_by_key(|worktree| (!is_shown(worktree), !is_changed(worktree)));
    let shown = listed.iter().filter(|worktree| is_shown(worktree)).count();
    let more = listed.len().saturating_sub(WORKTREES.max(shown));
    listed.truncate(WORKTREES.max(shown));
    (listed, more)
}

/// Under the list: how many are not in it.
fn more_words(more: usize) -> String {
    format!("{more} more {}", if more == 1 { "worktree" } else { "worktrees" })
}

/// A worktree in one line: its branch, how many files are changed, and its repository; the name
/// of its folder while the workspace has no such repository (any more), or for an engine that
/// does not say it.
pub fn worktree_line(worktree: &MemberWorktree, workspace: &Workspace) -> String {
    let branch = match worktree.branch.trim() {
        "" => "no branch",
        branch => branch,
    };
    let changed = match words::changed_in(worktree) {
        0 => String::new(),
        n => format!(" · {} changed", words::files(n)),
    };
    let repo = worktree
        .repo
        .as_deref()
        .and_then(|id| workspace.repos.iter().find(|repo| repo.id == id))
        .map(|repo| repo.name.trim())
        .filter(|name| !name.is_empty());
    let place = match repo.unwrap_or(worktree.name.trim()) {
        "" => String::new(),
        place => format!(" · {place}"),
    };
    format!("{branch}{changed}{place}")
}

/// Whether the row of a worktree has "Show changes": they can be looked at, and the computer they
/// are on is there now.
pub fn offers_changes(workspace: &Workspace, member: &Member, worktree: &MemberWorktree, listening: bool) -> bool {
    shows_changes(workspace, member, worktree) && workspace.presence_of(member, listening) == presence::ONLINE
}

/// The name of the agent of `member` behind `@`, when this person can ask it: it is on, and it
/// is that of somebody else.
pub fn to_ask<'a>(workspace: &Workspace, member: &'a Member) -> Option<&'a str> {
    if !workspace.takes_part() || member.me || member.left {
        return None;
    }
    let agent = member.agent.as_ref().filter(|agent| agent.is_on())?;
    Some(agent.handle.trim()).filter(|handle| !handle.is_empty())
}

/// What is said of a member whose Argus knows the chat and nothing else.
pub fn older_words(member: &Member) -> Option<&'static str> {
    let older = member.version == 1 && !member.me && !member.left;
    older.then_some(match member.role.as_str() {
        crate::api::team::VIEWER => "Argus 0.8.0: reads the chat only.",
        _ => "Argus 0.8.0: reads and writes the chat only.",
    })
}

/// The people of the workspace that is shown.
pub struct PeoplePage {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    mine: Entity<AgentCard>,
    /// The page of the worktree that is open.
    one: Entity<WorktreeView>,
    /// The members whose change is on its way, each with its workspace.
    busy: BTreeSet<(String, String)>,
    /// What the engine refused last about a member of a workspace.
    refusals: BTreeMap<(String, String), SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl PeoplePage {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        let mine = cx.new(|cx| AgentCard::new(data.clone(), cx));
        let one = cx.new(|cx| WorktreeView::new(state.clone(), data.clone(), cx));
        Self {
            state,
            data,
            mine,
            one,
            busy: BTreeSet::new(),
            refusals: BTreeMap::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Gives a member another role (`Some`), or removes the member.
    fn change(&mut self, workspace: String, member: String, role: Option<&'static str>, cx: &mut Context<Self>) {
        let key = (workspace.clone(), member.clone());
        if !self.busy.insert(key.clone()) {
            return;
        }
        self.refusals.remove(&key);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let data = self.data.clone();
        let task = state.read(cx).call(cx, move |client| match role {
            Some(role) => calls::set_role(client, &workspace, &member, role),
            None => calls::remove_member(client, &workspace, &member),
        });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            let refused = answer.as_ref().err().map(|error| error.to_string().replace('`', ""));
            match answer {
                Ok(workspace) => data.update(cx, |data, cx| data.took_workspace(workspace, cx)),
                Err(_) => data.update(cx, |data, cx| data.refresh(cx)),
            }
            this.update(cx, |this, cx| {
                this.busy.remove(&key);
                if let Some(why) = refused {
                    this.refusals.insert(key, why.into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The role of a member: for the admin a select and the way out, else a word.
    fn role(&self, workspace: &Workspace, member: &Member, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let word = || {
            div()
                .flex_none()
                .h(theme::BUTTON_SMALL)
                .line_height(theme::BUTTON_SMALL)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(words::role_of(member).to_string())
        };
        if !can_change(workspace, member) {
            return word().into_any_element();
        }
        let key = (workspace.id.clone(), member.id.clone());
        let busy = self.busy.contains(&key);
        let view = cx.entity().downgrade();
        let current = member.role.clone();
        let select = Button::new(SharedString::from(format!("team-member-role-{}", member.id)))
            .label(words::role(&member.role).to_string())
            .dropdown_caret(true)
            .dense()
            .rounded(theme::RADIUS_BUTTON)
            .loading(busy)
            .disabled(busy)
            .dropdown_menu({
                let (view, key, p) = (view.clone(), key.clone(), *p);
                move |menu, _, _| {
                    ROLES.iter().fold(menu, |menu, (role, name, text)| {
                        let (view, key, role) = (view.clone(), key.clone(), *role);
                        let on = current == role;
                        let item = parts::menu_item(*name, &[(*text).into()], &p);
                        menu.item(item.checked(on).on_click(move |_, _, cx| {
                            if !on {
                                let (workspace, member) = key.clone();
                                view.update(cx, |this, cx| this.change(workspace, member, Some(role), cx))
                                    .ok();
                            }
                        }))
                    })
                }
            });
        let (who, place) = (member.name.clone(), workspace.name.clone());
        let remove = Button::new(SharedString::from(format!("team-member-remove-{}", member.id)))
            .label("Remove")
            .ghost()
            .dense()
            .rounded(theme::RADIUS_BUTTON)
            .disabled(busy)
            .on_click(move |_, window, cx| {
                let (view, key) = (view.clone(), key.clone());
                Question::new(remove_title(&who, &place))
                    .text(REMOVE_TEXT)
                    .deletes("Remove member")
                    .ask(window, cx, move |_, cx| {
                        let (workspace, member) = key.clone();
                        view.update(cx, |this, cx| this.change(workspace, member, None, cx))
                            .ok();
                    });
            });
        // A member who left has no role to change: the word, and the way off the list.
        let role = match member.left {
            true => word().into_any_element(),
            false => select.into_any_element(),
        };
        h_flex()
            .flex_none()
            .gap(theme::SM)
            .child(role)
            .child(remove)
            .into_any_element()
    }

    fn row(
        &self,
        workspace: &Workspace,
        member: &Member,
        listening: bool,
        now: i64,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = workspace.presence_of(member, listening);
        // Under the name, not under the dot.
        let under = theme::DOT + theme::SM;
        let line = |child: AnyElement| div().w_full().min_w_0().pl(under).child(child);
        let name = div()
            .id(SharedString::from(format!("team-people-name-{}", member.id)))
            .min_w_0()
            .truncate()
            .text_size(theme::MESSAGE)
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.ink)
            .child(name_of(member))
            .tooltip(wide_tip(format!(
                "Fingerprint {}",
                words::fingerprint(&member.id, false)
            )));
        let handle = Some(member.handle.trim()).filter(|handle| !handle.is_empty() && !member.left);
        let head = h_flex()
            .w_full()
            .min_w_0()
            .h(theme::BUTTON_SMALL)
            .gap(theme::SM)
            .child(widgets::state_dot(
                SharedString::from(format!("team-people-dot-{}", member.id)),
                dot_of(member, state),
                p,
            ))
            .child(name)
            .children(handle.map(|handle| page::word(format!("@{handle}"), p)))
            .child(page::word(presence_words(member, state, now), p));
        let local = |at: i64| widgets::local_time(at as f64);
        let beside = Some(member).filter(|member| !member.left);
        let beside = beside.and_then(|member| agent_words::beside_name(member, workspace, now, &local));
        let agent = beside.map(|(dot, said)| {
            let by = member
                .agent
                .as_ref()
                .filter(|agent| agent.is_on())
                .and_then(|agent| agent.by.as_deref());
            let said = match by.map(agent_words::program) {
                Some(program) => format!("{said} · {program}"),
                None => said,
            };
            line(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(theme::SM)
                    .child(widgets::state_dot(
                        SharedString::from(format!("team-people-agent-{}", member.id)),
                        dot,
                        p,
                    ))
                    .child(quiet(said, p))
                    .into_any_element(),
            )
        });
        let older = older_words(member).map(|older| line(quiet(older, p).into_any_element()));
        let (worktrees, more) = worktrees_of(member);
        let worktrees = worktrees.into_iter().enumerate().map(|(ix, worktree)| {
            let show = offers_changes(workspace, member, worktree, listening).then(|| {
                let open = WorktreeOf {
                    member: member.id.clone(),
                    repo: worktree.repo.clone().unwrap_or_default(),
                    name: worktree.name.clone(),
                };
                let (state, id) = (self.state.clone(), workspace.id.clone());
                Button::new(SharedString::from(format!("team-worktree-show-{}-{ix}", member.id)))
                    .label("Show changes")
                    .dense()
                    .flex_none()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(move |_, _, cx| {
                        state.update(cx, |state, cx| state.open_worktree(&id, open.clone(), cx));
                    })
            });
            let said = quiet(worktree_line(worktree, workspace), p);
            line(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(theme::XS)
                    .text_color(p.dim)
                    .child(icons::dense::git_branch().size(px(11.)).flex_none())
                    .map(|row| match show {
                        // The button stands behind the words, not at the far end of the line.
                        Some(show) => row
                            .child(div().min_w_0().child(said))
                            .child(div().flex_none().pl(theme::XS).child(show)),
                        None => row.child(said),
                    })
                    .into_any_element(),
            )
        });
        let more = (more > 0).then(|| line(quiet(more_words(more), p).into_any_element()));
        let runs = member
            .running
            .iter()
            .filter(|_| !member.left)
            .map(|run| line(quiet(words::running(run), p).text_color(p.ink).into_any_element()));
        let guests = workspace.core.iter().flat_map(|core| &core.works);
        let guests = guests
            .filter(|work| work.member == member.id)
            .map(|work| line(works_line(&self.data, workspace, work, false, p, cx)));
        let why = self
            .refusals
            .get(&(workspace.id.clone(), member.id.clone()))
            .map(|why| line(refused(why.clone(), p)));
        let left = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(2.))
            .child(head)
            .children(agent)
            .children(older)
            .children(worktrees)
            .children(more)
            .children(runs)
            .children(guests)
            .children(why);
        let ask = to_ask(workspace, member).map(|handle| {
            let (data, id, text) = (self.data.clone(), workspace.id.clone(), format!("@{handle} "));
            Button::new(SharedString::from(format!("team-member-ask-{}", member.id)))
                .label("Ask")
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .tooltip(format!("Write to {}'s agent", agent_words::person(&member.name)))
                .on_click(move |_, _, cx| data.update(cx, |data, cx| data.write(&id, text.clone(), cx)))
        });
        let right = h_flex()
            .flex_none()
            .gap(theme::SM)
            .children(ask)
            .child(self.role(workspace, member, p, cx));
        page::list_line(left, Some(right.into_any_element())).into_any_element()
    }
}

impl Render for PeoplePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.read(cx).place.open_worktree().is_some() {
            return div().size_full().child(self.one.clone()).into_any_element();
        }
        let p = theme::palette(cx);
        let data = self.data.read(cx);
        let Some(workspace) = data.shown_workspace(cx) else {
            return div().size_full().into_any_element();
        };
        let (listening, now) = (data.listening(), unix_now());
        let alone = workspace.members.iter().filter(|member| !member.left).count() < 2;
        let invite = data
            .row(&workspace.id)
            .and_then(|row| page::invite_button("team-people-invite", &self.data, row, alone));
        let pause = workspace.takes_part().then(|| {
            let (data, id) = (self.data.clone(), workspace.id.clone());
            let paused = workspace.agents_paused.is_some();
            parts::head_button("team-people-pause")
                .label(if paused {
                    "Let the agents work"
                } else {
                    "Pause all agents"
                })
                .loading(self.data.read(cx).is_busy(PAUSE))
                .on_click(move |_, _, cx| data.update(cx, |data, cx| data.pause_agents(&id, !paused, cx)))
                .into_any_element()
        });
        let rows: Vec<AnyElement> = workspace
            .members
            .iter()
            .map(|member| self.row(&workspace, member, listening, now, &p, cx))
            .collect();
        let note = match (alone, workspace.is_admin()) {
            (true, _) => "Nobody else yet. Invite your teammates, and they show here.",
            (_, true) => FOR_ADMIN,
            (_, false) => FOR_OTHERS,
        };
        let note = div()
            .w_full()
            .text_size(theme::CAPTION)
            .text_color(p.dim)
            .child(note)
            .into_any_element();
        let mine = workspace.takes_part().then(|| self.mine.clone().into_any_element());
        let members = page::group(Some("Members".into()), rows, "Nobody is here yet.", &p);
        page::list_page(
            "team-people",
            "People",
            online_words(workspace.online(listening) as i64),
            pause.into_iter().chain(invite).collect(),
            mine.into_iter().chain([members, note]).collect(),
            &p,
        )
    }
}

/// How many members are there now, as the sidebar and the page say it.
pub fn online_words(online: i64) -> String {
    match online {
        ..=0 => "nobody online".into(),
        n => format!("{n} online"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::Running;

    #[test]
    fn the_dot_says_whether_a_member_is_here_and_works() {
        let member = |state: &str, runs: usize| Member {
            state: state.into(),
            running: vec![Running::default(); runs],
            last_seen: Some("2026-12-29T10:00:00Z".into()),
            ..Default::default()
        };
        let workspace = Workspace::default();
        let dot = |member: &Member, listening: bool| dot_of(member, workspace.presence_of(member, listening));
        let says = |member: &Member, listening: bool, now: i64| {
            presence_words(member, workspace.presence_of(member, listening), now)
        };
        assert_eq!(dot(&member("online", 1), true), DotState::Working);
        assert_eq!(dot(&member("online", 0), true), DotState::Up);
        assert_eq!(
            dot(&member("away", 1), true),
            DotState::Idle,
            "what ran is not known to run still"
        );
        assert_eq!(dot(&member("never", 0), true), DotState::Unknown);
        assert_eq!(dot(&member("later", 0), true), DotState::Unknown);
        assert_eq!(says(&member("online", 0), true, 0), "Online");
        assert_eq!(says(&member("never", 0), true, 0), "Not seen yet");
        assert!(says(&member("away", 0), true, 1_798_541_100).starts_with("Away · last seen "));
        let unseen = Member {
            state: "away".into(),
            ..Default::default()
        };
        assert_eq!(says(&unseen, true, 0), "Away");
        // A teammate is online whatever the link of this computer does; this computer is not.
        assert_eq!(dot(&member("online", 0), false), DotState::Up);
        let me = Member {
            me: true,
            ..member("online", 1)
        };
        assert_eq!(dot(&me, true), DotState::Working);
        assert_eq!(dot(&me, false), DotState::Idle, "no green dot with the link off");
        assert_eq!(says(&me, false, 0), "Your teammates do not see this computer now");
        // A member who left is not away.
        let left = Member {
            left: true,
            ..member("away", 0)
        };
        assert_eq!(dot(&left, true), DotState::Unknown);
        assert_eq!(says(&left, true, 1_798_541_100), "Left the workspace");
    }

    #[test]
    fn only_the_agent_of_somebody_else_that_is_on_can_be_asked() {
        use crate::api::team;
        use crate::api::workspace::{MemberAgent, level};
        let shop = |role: &str| Workspace {
            role: role.into(),
            ..Default::default()
        };
        let member = |may_do: &str, me: bool| Member {
            me,
            agent: Some(MemberAgent {
                handle: "saraa-agent".into(),
                level: may_do.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let team = shop(team::PARTICIPANT);
        assert_eq!(to_ask(&team, &member(level::ANSWERS, false)), Some("saraa-agent"));
        assert_eq!(to_ask(&team, &member(level::OFF, false)), None);
        assert_eq!(to_ask(&team, &member(level::ANSWERS, true)), None);
        assert_eq!(to_ask(&team, &Member::default()), None, "it says nothing of an agent");
        // A viewer cannot start one.
        assert_eq!(to_ask(&shop(team::VIEWER), &member(level::ANSWERS, false)), None);
        let left = Member {
            left: true,
            ..member(level::ANSWERS, false)
        };
        assert_eq!(to_ask(&team, &left), None);
        let version = |version: i64| Member {
            version,
            ..Default::default()
        };
        assert!(older_words(&version(1)).is_some());
        assert_eq!((older_words(&version(2)), older_words(&version(0))), (None, None));
    }

    #[test]
    fn changes_are_offered_while_their_computer_is_there_and_shows_them() {
        use crate::api::team;
        let shop = Workspace {
            role: team::PARTICIPANT.into(),
            repos: vec![crate::api::workspace::Repo {
                id: "r_web".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let member = |state: &str| Member {
            state: state.into(),
            ..Default::default()
        };
        let tree = |open: bool| MemberWorktree {
            repo: Some("r_web".into()),
            open,
            ..Default::default()
        };
        let offers = |state: &str, open: bool| offers_changes(&shop, &member(state), &tree(open), true);
        assert!(
            offers(presence::ONLINE, true),
            "also with nothing changed since the last commit"
        );
        assert!(!offers(presence::ONLINE, false), "not switched on over there");
        assert!(!offers(presence::AWAY, true), "nobody answers");
    }

    #[test]
    fn a_folder_that_is_shown_never_falls_out_of_the_list() {
        let tree = |name: &str, changed: i64, open: bool| MemberWorktree {
            name: name.into(),
            changed_count: changed,
            open,
            ..Default::default()
        };
        let member = |me: bool, worktrees: Vec<MemberWorktree>| Member {
            me,
            worktrees,
            ..Default::default()
        };
        let names =
            |member: &Member| -> Vec<String> { worktrees_of(member).0.iter().map(|w| w.name.clone()).collect() };
        // Four copies with changes came first, and "web" was under "2 more worktrees".
        let copies = ["one", "two", "three", "four"].map(|name| tree(name, 1, false));
        let mut all = copies.to_vec();
        all.extend([tree("clean", 0, false), tree("web", 1, true)]);
        let saraa = member(false, all.clone());
        assert_eq!(names(&saraa), ["web", "one", "two", "three"]);
        assert_eq!(worktrees_of(&saraa).1, 2);
        // All that are shown are listed, also those with nothing since the last commit: what was
        // committed in them can be looked at too.
        let shown = ["a", "b", "c", "d", "e"].map(|name| tree(name, 0, true));
        all.extend(shown);
        let saraa = member(false, all.clone());
        assert_eq!(names(&saraa), ["web", "a", "b", "c", "d", "e"]);
        assert_eq!(worktrees_of(&saraa).1, 5);
        // The own ones have no button: the list stays short.
        assert_eq!(names(&member(true, all)), ["one", "two", "three", "four"]);
    }

    #[test]
    fn the_worktrees_with_changes_stand_before_the_others_and_the_rest_is_counted() {
        let tree = |name: &str, changed: i64| MemberWorktree {
            name: name.into(),
            branch: format!("feat/{name}"),
            dirty: changed > 0,
            changed_count: changed,
            ..Default::default()
        };
        let member = Member {
            worktrees: vec![tree("a", 0), tree("b", 2), tree("c", 0), tree("d", 1), tree("e", 0)],
            ..Default::default()
        };
        let names =
            |member: &Member| -> Vec<String> { worktrees_of(member).0.iter().map(|w| w.name.clone()).collect() };
        assert_eq!(names(&member), ["b", "d", "a", "c"]);
        assert_eq!(worktrees_of(&member).1, 1);
        assert_eq!(
            (more_words(1), more_words(6)),
            ("1 more worktree".into(), "6 more worktrees".into())
        );
        let team = Workspace {
            repos: vec![crate::api::workspace::Repo {
                id: "r_web".into(),
                name: "web".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let line = |worktree: &MemberWorktree| worktree_line(worktree, &team);
        assert_eq!(line(&tree("b", 2)), "feat/b · 2 files changed · b");
        assert_eq!(line(&tree("a", 0)), "feat/a · a");
        assert_eq!(line(&MemberWorktree::default()), "no branch");
        // Two worktrees of one branch are told apart by their repositories.
        let of = |repo: &str| MemberWorktree {
            repo: Some(repo.into()),
            ..tree("a", 0)
        };
        assert_eq!(line(&of("r_web")), "feat/a · web");
        assert_eq!(
            line(&of("r_gone")),
            "feat/a · a",
            "a repository that is not here any more"
        );
        // What a member who left worked on is not listed.
        let left = Member { left: true, ..member };
        assert!(names(&left).is_empty() && worktrees_of(&left).1 == 0);
        assert_eq!(
            (online_words(0), online_words(2)),
            ("nobody online".into(), "2 online".into())
        );
    }
}
