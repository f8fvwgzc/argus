//! The panel at the right of the chat, in a wide window: what the other pages of the workspace
//! show, in short. Who is there and what their agents do, the open branches, and the files two
//! members change at once.
//!
//! ```text
//!  People · 4 online ───────────────
//!  ● Bat (you)                 Admin
//!    agent works on #fix-login
//!  ○ Tomo                Participant
//!    agent answers
//!  Branches ────────────────────────
//!  #fix-login           ● Fix needed
//!  #dark-mode           ○ Up to date
//!  Same file changed by two ────────
//!  web  src/cart.rs
//!  Also changed by Tomo on dark-mode
//! ```
//!
//! What a row says is worked out where its page is (`people_page.rs`, `branches/words.rs`), so
//! the two never say different things.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex};

use super::agent_words::beside_name;
use super::branches::words::{Standing, standing};
use super::branches_page::{NO_OVERLAP, OVERLAPS, changed_by, quiet};
use super::data::TeamData;
use super::page::word;
use super::people_page::{dot_of, name_of, online_words, presence_words};
use super::words;
use crate::api::team::{Member, Overlap, Workspace};
use crate::api::workspace::{Branch, Of};
use crate::theme::{self, Palette};
use crate::ui::widgets::{self, wide_tip};
use crate::ui::{icons, parts};

/// How many branches are listed; the page of the branches has them all.
const BRANCHES: usize = 8;

/// A row of the panel under its heading.
fn row() -> gpui::Div {
    v_flex()
        .w_full()
        .min_w_0()
        .px(parts::LIST_INSET)
        .py(theme::SM)
        .gap(px(2.))
}

/// The rows of a section, or what it says while it has none.
fn rows(rows: Vec<AnyElement>, nothing: &'static str, p: &Palette) -> Vec<AnyElement> {
    if !rows.is_empty() {
        return rows;
    }
    vec![
        div()
            .px(parts::LIST_INSET)
            .py(theme::SM)
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(nothing)
            .into_any_element(),
    ]
}

fn member_row(workspace: &Workspace, member: &Member, listening: bool, now: i64, p: &Palette) -> AnyElement {
    let state = workspace.presence_of(member, listening);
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
                .child(name_of(member)),
        )
        .child(word(words::role_of(member).to_string(), p));
    // Under the name, not under the dot. Of a member who left nothing more is known.
    let under = |line: gpui::Div| div().w_full().min_w_0().pl(theme::DOT + theme::SM).child(line);
    let here = Some(member).filter(|member| !member.left);
    let local = |at: i64| widgets::local_time(at as f64);
    let agent = here.and_then(|member| beside_name(member, workspace, now, &local));
    let runs = here.into_iter().flat_map(|member| &member.running);
    let runs = runs.map(|run| under(quiet(words::running(run), p)));
    div()
        .id(SharedString::from(format!("team-member-{}", member.id)))
        .child(
            row()
                .child(head)
                .children(agent.map(|(_, said)| under(quiet(said, p))))
                .children(runs),
        )
        .tooltip(wide_tip(presence_words(member, state, now)))
        .into_any_element()
}

/// A branch: its name and how it stands. A click opens it.
fn branch_row(
    workspace: &Workspace,
    branch: &Branch,
    listening: bool,
    data: &Entity<TeamData>,
    p: &Palette,
) -> AnyElement {
    let standing = standing(workspace, branch, listening);
    let color = if standing == Standing::FixNeeded { p.warn } else { p.dim };
    let words: SharedString = standing.words().into();
    let (hover, tip) = (p.hover, SharedString::from(format!("#{}\n{words}", branch.name)));
    let (data, id, of) = (data.clone(), branch.id.clone(), workspace.id.clone());
    h_flex()
        .id(SharedString::from(format!("team-panel-branch-{}", branch.id)))
        .w_full()
        .min_w_0()
        .h(theme::BUTTON)
        .px(parts::LIST_INSET)
        .gap(theme::SM)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| {
            let state = data.read(cx).app_state().clone();
            state.update(cx, |state, cx| state.open_branch(&of, &id, Of::Together, cx));
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::CAPTION)
                .text_color(p.ink)
                .child(format!("#{}", branch.name)),
        )
        .child(widgets::state_dot(
            SharedString::from(format!("team-panel-branch-dot-{}", branch.id)),
            standing.dot(),
            p,
        ))
        .child(
            div()
                .max_w(px(140.))
                .min_w_0()
                .truncate()
                .text_size(theme::LABEL)
                .text_color(color)
                .child(words),
        )
        .tooltip(wide_tip(tip))
        .into_any_element()
}

fn overlap_row(workspace: &Workspace, overlap: &Overlap, p: &Palette, cx: &App) -> AnyElement {
    let path: SharedString = overlap.path.clone().into();
    let who = changed_by(workspace, overlap);
    // With several repositories a path alone says too little.
    let repo = overlap.repo.as_deref().filter(|_| workspace.repos.len() > 1);
    let repo = repo
        .map(|id| workspace.repo_name(id).to_string())
        .filter(|name| !name.is_empty());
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
                        .children(repo.map(|repo| word(repo, p)))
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
    let online = online_words(workspace.online(listening) as i64);
    let branches: Vec<AnyElement> = workspace
        .open_branches()
        .take(BRANCHES)
        .map(|branch| branch_row(workspace, branch, listening, data, p))
        .collect();
    let overlaps = workspace.overlaps.iter().map(|o| overlap_row(workspace, o, p, cx));
    let overlaps: Vec<AnyElement> = overlaps.collect();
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
                .child(parts::list_section(format!("People · {online}"), p))
                .children(members)
                .child(parts::list_section("Branches", p))
                .children(rows(branches, "No branch yet.", p))
                .child(parts::list_section(OVERLAPS, p))
                .children(rows(overlaps, NO_OVERLAP, p))
                .overflow_y_scrollbar(),
        )
        .into_any_element()
}
