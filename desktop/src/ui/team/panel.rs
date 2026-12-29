//! The panel at the right of the Team page: who is in the workspace and what each one works on,
//! the branches that are shared, and the files two members change at once.
//!
//! ```text
//!  MEMBERS ─────────────────────────
//!  ● Bat                       Admin
//!    argus/12-cart-totals · 3 files
//!    Codex · issue 12 · task 2 of 5
//!  SHARED BRANCHES ─────────────────
//!  fix/price-rounding
//!  Bat · 2 files             [Fetch]
//!  OVERLAPS ────────────────────────
//!  apps/api/src/checkout/charge.ts
//!  Bat on argus/12-cart-totals
//! ```
//!
//! Every row keeps its height when a poll answers: a state changes the words of a row and its
//! button, never where the row is.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, h_flex, v_flex};

use super::data::TeamData;
use super::dialogs::{self, Ask};
use super::words::{self, Branch};
use crate::api::team::{Member, Overlap, Shared, Workspace, presence};
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::widgets::{self, DotState, wide_tip};
use crate::ui::{icons, parts};

/// A row of the panel under its heading.
fn row() -> gpui::Div {
    v_flex()
        .w_full()
        .min_w_0()
        .px(parts::LIST_INSET)
        .py(theme::SM)
        .gap(px(2.))
}

/// A quiet second line of a row.
fn quiet(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .truncate()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(text.into())
}

/// What a section says while it has nothing.
fn nothing(text: &'static str, p: &Palette) -> AnyElement {
    div()
        .px(parts::LIST_INSET)
        .py(theme::SM)
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(text)
        .into_any_element()
}

/// The dot of a member. `state`: what [`Workspace::presence_of`] says of the member.
pub(super) fn dot_of(member: &Member, state: &str) -> DotState {
    match state {
        presence::ONLINE if !member.running.is_empty() => DotState::Working,
        presence::ONLINE => DotState::Up,
        presence::AWAY => DotState::Idle,
        _ => DotState::Unknown,
    }
}

/// What the dot of a member says, for the tooltip of the row. `state`: as for [`dot_of`].
pub(super) fn presence_words(member: &Member, state: &str, now: i64) -> String {
    let seen = member.last_seen.as_deref().and_then(crate::api::team::unix_of);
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

fn member_row(workspace: &Workspace, member: &Member, listening: bool, now: i64, p: &Palette) -> AnyElement {
    let state = workspace.presence_of(member, listening);
    let name: SharedString = match member.me {
        true => format!("{} (you)", member.name).into(),
        false => member.name.clone().into(),
    };
    let head = h_flex()
        .w_full()
        .min_w_0()
        .gap(theme::SM)
        .child(widgets::state_dot(
            SharedString::from(format!("team-dot-{}", member.id)),
            dot_of(member, state),
            p,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::CAPTION)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(name),
        )
        .child(
            div()
                .flex_none()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(words::role_of(member).to_string()),
        );
    // Under the name, not under the dot.
    let under = theme::DOT + theme::SM;
    // What a member who left worked on is not shown: it is not known any more.
    let here = Some(member).filter(|member| !member.left);
    let work = here.and_then(words::work_of).map(|worktree| {
        let changed = words::changed_in(worktree);
        let line = match changed {
            0 => worktree.branch.clone(),
            n => format!("{} · {}", worktree.branch, words::files(n)),
        };
        h_flex()
            .w_full()
            .min_w_0()
            .pl(under)
            .gap(theme::XS)
            .text_color(p.dim)
            .child(icons::dense::git_branch().size(px(11.)).flex_none())
            .child(quiet(line, p))
    });
    let runs = here
        .into_iter()
        .flat_map(|member| &member.running)
        .map(|run| div().pl(under).child(quiet(words::running(run), p).text_color(p.ink)));
    div()
        .id(SharedString::from(format!("team-member-{}", member.id)))
        .child(row().child(head).children(work).children(runs))
        .tooltip(wide_tip(presence_words(member, state, now)))
        .into_any_element()
}

/// A small button of a row.
fn act(id: String, label: &'static str) -> Button {
    Button::new(SharedString::from(id))
        .label(label)
        .dense()
        .rounded(theme::RADIUS_BUTTON)
}

fn shared_row(workspace: &Workspace, shared: &Shared, data: &Entity<TeamData>, p: &Palette, cx: &App) -> AnyElement {
    let state = words::branch_state(shared);
    let busy = data.read(cx).is_busy(&shared.id);
    let may = workspace.takes_part();
    let call = |run: fn(&mut TeamData, &str, &str, &mut gpui::Context<TeamData>)| {
        let (data, workspace, id) = (data.clone(), workspace.id.clone(), shared.id.clone());
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
            data.update(cx, |data, cx| run(data, &workspace, &id, cx));
        }
    };
    let whose = match shared.mine {
        true => "You".to_string(),
        false => shared.member_name.clone(),
    };
    let facts = format!("{whose} · {}", words::files(shared.files));
    let (line, tone, button): (String, gpui::Hsla, Option<Button>) = match &state {
        Branch::Mine => (
            facts,
            p.dim,
            Some(
                act(format!("team-unshare-{}", shared.id), "Stop sharing")
                    .ghost()
                    .loading(busy)
                    .on_click(call(TeamData::unshare)),
            ),
        ),
        // Newer commits than those that are here: the same button, and why under it.
        Branch::Offered | Branch::Newer => (
            facts,
            p.dim,
            may.then(|| {
                act(format!("team-fetch-{}", shared.id), "Fetch")
                    .loading(busy)
                    .on_click(call(TeamData::fetch))
            }),
        ),
        Branch::Fetching(bytes) => (
            format!("Fetching · {}", widgets::size(*bytes)),
            p.dim,
            Some(
                act(format!("team-fetching-{}", shared.id), "Fetch")
                    .loading(true)
                    .disabled(true),
            ),
        ),
        Branch::Failed(_) => (
            "The fetch failed".into(),
            p.bad,
            may.then(|| {
                act(format!("team-again-{}", shared.id), "Try again")
                    .loading(busy)
                    .on_click(call(TeamData::fetch))
            }),
        ),
        Branch::Fetched => (
            format!("{facts} · fetched"),
            p.dim,
            may.then(|| {
                // It asks first: the worktree holds a teammate's code.
                let ask = Ask::OpenWorktree {
                    workspace: workspace.id.clone(),
                    shared: shared.id.clone(),
                    branch: shared.branch.clone(),
                };
                let data = data.clone();
                act(format!("team-open-{}", shared.id), "Open in a worktree")
                    .loading(busy)
                    .on_click(move |_, window, cx| dialogs::open(ask.clone(), &data, window, cx))
            }),
        ),
        // Fetched again by this app after it was opened: the worktree is moved by a click.
        Branch::Opened(_) => (
            format!("{facts} · opened"),
            p.dim,
            (may && words::update_offered(shared, data.read(cx).is_behind(&shared.id))).then(|| {
                act(format!("team-update-{}", shared.id), words::UPDATE)
                    .loading(busy)
                    .on_click(call(TeamData::forward))
            }),
        ),
    };
    let under: Option<AnyElement> = match &state {
        Branch::Failed(why) => Some(
            div()
                .w_full()
                .min_w_0()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(why.clone())
                .into_any_element(),
        ),
        Branch::Newer => Some(quiet(words::NEWER, p).into_any_element()),
        Branch::Opened(worktree) => Some(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(theme::XS)
                .text_color(p.dim)
                .child(icons::dense::worktree().size(px(11.)).flex_none())
                .child(quiet(worktree.clone(), p))
                .into_any_element(),
        ),
        _ => None,
    };
    let branch: SharedString = shared.branch.clone().into();
    row()
        .child(
            div()
                .id(SharedString::from(format!("team-branch-{}", shared.id)))
                .w_full()
                .min_w_0()
                .truncate()
                .font_family(theme::mono(cx))
                .text_size(theme::LABEL)
                .text_color(p.ink)
                .child(branch.clone())
                .tooltip(wide_tip(branch)),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                // As high as its button, with one or without: the row does not grow when the
                // state changes.
                .h(theme::BUTTON_SMALL)
                .gap(theme::SM)
                .child(quiet(line, p).flex_1().text_color(tone))
                .children(button.map(|button| div().flex_none().child(button))),
        )
        .children(under)
        .into_any_element()
}

fn overlap_row(overlap: &Overlap, p: &Palette, cx: &App) -> AnyElement {
    let path: SharedString = overlap.path.clone().into();
    let who: Vec<String> = overlap
        .members
        .iter()
        .map(|member| match member.branch.trim() {
            "" => member.name.clone(),
            branch => format!("{} on {branch}", member.name),
        })
        .collect();
    let who = match who.is_empty() {
        true => "A teammate changed it too".to_string(),
        false => format!("Also changed by {}", who.join(", ")),
    };
    div()
        .id(SharedString::from(format!("team-overlap-{}", overlap.path)))
        .child(
            row()
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap(theme::XS)
                        .child(icons::dense::alert().size(px(11.)).flex_none().text_color(p.warn))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(theme::mono(cx))
                                .text_size(theme::LABEL)
                                .text_color(p.ink)
                                .child(path.clone()),
                        ),
                )
                .child(quiet(who.clone(), p)),
        )
        .tooltip(wide_tip(format!("{path}\n{who}")))
        .into_any_element()
}

/// The panel of a workspace.
/// `listening`: the link of this computer carries something (`GET team`), which decides
/// whether this computer counts as online.
pub fn panel(
    workspace: &Workspace,
    listening: bool,
    data: &Entity<TeamData>,
    now: i64,
    p: &Palette,
    cx: &App,
) -> AnyElement {
    let members = workspace
        .members
        .iter()
        .map(|member| member_row(workspace, member, listening, now, p));
    let online = workspace.online(listening);
    let shared: Vec<AnyElement> = workspace
        .shared
        .iter()
        .map(|shared| shared_row(workspace, shared, data, p, cx))
        .collect();
    let overlaps: Vec<AnyElement> = workspace.overlaps.iter().map(|o| overlap_row(o, p, cx)).collect();
    let heading = |label: String| parts::list_section(label, p);
    v_flex()
        .id("team-panel")
        .flex_none()
        .w(theme::SHEET_NARROW)
        .h_full()
        .border_l_1()
        .border_color(p.hairline)
        .child(
            v_flex()
                .size_full()
                .pb(theme::LG)
                .child(heading(format!("Members · {online} online")))
                .children(members)
                .child(heading("Shared branches".into()))
                .when(shared.is_empty(), |s| {
                    s.child(nothing("No branch is shared. Share branch offers one to the team.", p))
                })
                .children(shared)
                .child(heading("Overlaps".into()))
                .when(overlaps.is_empty(), |s| {
                    s.child(nothing("No file is changed by two members at once.", p))
                })
                .children(overlaps)
                .overflow_y_scrollbar(),
        )
        .into_any_element()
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
}
