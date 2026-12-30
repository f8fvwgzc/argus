//! The list of the branches of a workspace: a row of two lines for each.
//!
//! ```text
//!  ┌──────────────────────────────────────────────────────────────┐
//!  │ #fix-login   web  api                          ● Fix needed  │
//!  │ Saraa's agent, Tomo · 5 files · web #12 draft         14:20  │
//!  │ #dark-mode   web                               ○ Up to date  │
//!  └──────────────────────────────────────────────────────────────┘
//! ```
//!
//! A row opens the page of the branch. In a narrow page the pull requests go first: they are on
//! that page too.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{h_flex, v_flex};

use super::words::{self, Standing};
use crate::api::team::{Workspace, unix_of};
use crate::api::workspace::{Branch, Of};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::parts;
use crate::ui::team::page;
use crate::ui::widgets::{self, wide_tip};

/// The least room at the right for a state, so that the states of the rows stand in one line.
const STATE: gpui::Pixels = px(120.);

/// What a row needs besides the branch.
pub struct Look<'a> {
    pub workspace: &'a Workspace,
    pub state: &'a Entity<AppState>,
    pub listening: bool,
    /// The page has room for the pull requests in the small line.
    pub wide: bool,
    pub now: i64,
}

pub fn row(look: &Look, branch: &Branch, p: &Palette) -> AnyElement {
    let standing = words::standing(look.workspace, branch, look.listening);
    let (chips, more) = words::chips(look.workspace, branch, look.wide);
    let facts: SharedString = words::facts(look.workspace, branch, look.wide).into();
    let state: SharedString = standing.words().into();
    let when = unix_of(&branch.at).map(|at| widgets::when_short(at, look.now));
    let name = h_flex()
        .w_full()
        .min_w_0()
        .gap(theme::SM)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(theme::MESSAGE)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(format!("#{}", branch.name)),
        )
        .child(
            h_flex()
                .flex_none()
                .gap(theme::XS)
                .children(chips.into_iter().map(|name| parts::badge(name, p)))
                .children((more > 0).then(|| parts::badge(format!("+{more}"), p))),
        );
    let left = v_flex().w_full().min_w_0().gap(px(2.)).child(name).child(
        div()
            .id(SharedString::from(format!("branch-row-facts-{}", branch.id)))
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .font_features(theme::tabular())
            .child(facts.clone())
            .tooltip(wide_tip(facts)),
    );
    let color = if standing == Standing::FixNeeded { p.warn } else { p.dim };
    let right = v_flex()
        .min_w(STATE)
        .max_w(px(260.))
        .items_end()
        .gap(px(2.))
        .child(
            h_flex()
                .max_w_full()
                .h(px(20.))
                .gap(theme::ICON_GAP)
                .child(widgets::state_dot(
                    SharedString::from(format!("branch-row-dot-{}", branch.id)),
                    standing.dot(),
                    p,
                ))
                .child(
                    div()
                        .id(SharedString::from(format!("branch-row-state-{}", branch.id)))
                        .min_w_0()
                        .truncate()
                        .text_size(theme::LABEL)
                        .text_color(color)
                        .child(state.clone())
                        .tooltip(wide_tip(state)),
                ),
        )
        .children(when.map(|when| {
            div()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(when)
        }));
    let hover = p.hover;
    let (state, workspace, id) = (look.state.clone(), look.workspace.id.clone(), branch.id.clone());
    page::list_line(left, Some(right.into_any_element()))
        .id(SharedString::from(format!("branch-row-{}", branch.id)))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .when(!branch.is_open(), |s| s.opacity(0.75))
        .on_click(move |_, _, cx| {
            state.update(cx, |state, cx| state.open_branch(&workspace, &id, Of::Together, cx));
        })
        .into_any_element()
}
