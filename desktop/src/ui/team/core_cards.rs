//! An agent of a member wants to work on this computer, and the person who made the workspace
//! did not decide yet: what a yes means, and the two answers. The card stands at the top of the
//! chat, of the page Repositories and of the start page; the menu-bar panel has the same one,
//! narrow.
//!
//! ```text
//!  ┌──────────────────────────────────────────────────────────────────┐
//!  │ • Tomo's agent wants to work on this computer                     │
//!  │   The code stays on this computer. The agents read it here and …  │
//!  │   Your answer is for the agents of all members of this workspace. │
//!  │                          [Not now] [Allow for this workspace]     │
//!  └──────────────────────────────────────────────────────────────────┘
//! ```
//!
//! No agent of a member works here before the yes. The whole text stands on the card, and
//! nowhere behind a tip: it is what the person says yes to. There is one card for a workspace,
//! however many ask: the answer is one for all of them.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ElementId, Entity, FontWeight, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::core_words;
use super::data::{TeamData, core_key, guest_key};
use crate::api::team::Workspace;
use crate::api::workspace::{CoreAsk, CoreWork};
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::widgets::{self, DotState};

/// How many cards stand on a page at once; the others are counted.
const CARDS: usize = 2;

/// How many more workspaces wait behind the cards, in words.
fn more(cards: usize) -> Option<String> {
    match cards.saturating_sub(CARDS) {
        0 => None,
        1 => Some("The same is asked in 1 more workspace.".into()),
        n => Some(format!("The same is asked in {n} more workspaces.")),
    }
}

/// A workspace whose maker is asked.
#[derive(Debug, Clone, PartialEq)]
pub struct Asking {
    /// The id of the workspace, and its name.
    pub workspace: String,
    pub name: String,
    pub asks: Vec<CoreAsk>,
}

/// The agents that wait for the decision in one workspace. `None`: nobody asks, or it was
/// decided.
pub fn asking(workspace: &Workspace) -> Option<Asking> {
    let core = workspace.core.as_ref()?;
    let waits = core.open.is_none() && !core.asks.is_empty();
    waits.then(|| Asking {
        workspace: workspace.id.clone(),
        name: workspace.name.clone(),
        asks: core.asks.clone(),
    })
}

/// The cards. `of`: that of one workspace; none: those of all of them, each with the name of its
/// workspace.
pub(super) fn cards(data: &Entity<TeamData>, of: Option<&str>, p: &Palette, cx: &App) -> Vec<AnyElement> {
    let held = data.read(cx);
    let asks: Vec<Asking> = match of {
        Some(id) => held
            .workspace(id)
            .and_then(|workspace| asking(workspace))
            .into_iter()
            .collect(),
        None => {
            let waits = held.rows().iter().filter(|row| !held.core_asks_of(row).is_empty());
            let theirs = waits.filter_map(|row| held.workspace(&row.id));
            theirs.filter_map(|workspace| asking(workspace)).collect()
        }
    };
    let behind = more(asks.len());
    let mut cards: Vec<AnyElement> = asks
        .iter()
        .take(CARDS)
        .map(|one| {
            let shown = Shown {
                named: of.is_none(),
                busy: held.is_busy(&core_key(&one.workspace)),
                inset: theme::LG,
            };
            let (data, id) = (data.clone(), one.workspace.clone());
            card(one, shown, p, move |open, cx| {
                data.update(cx, |data, cx| data.set_core(&id, open, cx));
            })
        })
        .collect();
    cards.extend(behind.map(|behind| {
        div()
            .px(theme::LG)
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(behind)
            .into_any_element()
    }));
    cards
}

/// An agent of a member that works on this computer now, with "Stop": on the page of the people
/// under its member, and over a branch.
pub(super) fn works_line(
    data: &Entity<TeamData>,
    workspace: &Workspace,
    work: &CoreWork,
    wide: bool,
    p: &Palette,
    cx: &App,
) -> AnyElement {
    let id = |what: &str| SharedString::from(format!("team-guest-{what}-{}", work.id));
    let stop = {
        let (data, workspace, work) = (data.clone(), workspace.id.clone(), work.id.clone());
        Button::new(id("stop"))
            .label("Stop")
            .dense()
            .flex_none()
            .rounded(theme::RADIUS_BUTTON)
            .loading(data.read(cx).is_busy(&guest_key(&work)))
            .on_click(move |_, _, cx| data.update(cx, |data, cx| data.stop_guest(&workspace, &work, cx)))
    };
    let runs = core_words::runs_now(work).map(|runs| {
        div()
            .w_full()
            .truncate()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(runs)
    });
    h_flex()
        .w_full()
        .min_w_0()
        .gap(theme::SM)
        .child(widgets::state_dot(id("dot"), DotState::Working, p))
        .child(
            v_flex()
                .min_w_0()
                .map(|s| match wide {
                    true => s.flex_1().text_size(theme::CAPTION),
                    false => s.text_size(theme::LABEL),
                })
                .text_color(p.ink)
                .child(div().w_full().truncate().child(core_words::works_here(work, workspace)))
                .children(runs),
        )
        .child(stop)
        .into_any_element()
}

/// How a card is shown.
pub struct Shown {
    /// With the name of the workspace: the page does not say it.
    pub named: bool,
    /// The answer is on its way.
    pub busy: bool,
    /// The room at its left and right.
    pub inset: Pixels,
}

/// One card. `answer` gets whether the agents may work here.
pub fn card(one: &Asking, shown: Shown, p: &Palette, answer: impl Fn(bool, &mut App) + Clone + 'static) -> AnyElement {
    let id = |what: &str| ElementId::from(SharedString::from(format!("team-core-{what}-{}", one.workspace)));
    let button = |what: &str, label: &'static str, open: bool| {
        let answer = answer.clone();
        Button::new(id(what))
            .label(label)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .disabled(shown.busy)
            .on_click(move |_, _, cx| answer(open, cx))
    };
    let text = |text: SharedString| div().w_full().text_size(theme::CAPTION).text_color(p.dim).child(text);
    let title = core_words::wants(&one.asks, shown.named.then_some(one.name.as_str())).unwrap_or_default();
    v_flex()
        .w_full()
        .flex_none()
        .min_w_0()
        .px(shown.inset)
        .py(theme::MD)
        .gap(theme::SM)
        .rounded(theme::RADIUS_CARD)
        .border_1()
        .border_color(p.hairline)
        .bg(p.surface)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(theme::SM)
                .child(
                    // In the middle of the first line of the words.
                    h_flex()
                        .flex_none()
                        .h(px(20.))
                        .child(widgets::state_dot(id("dot"), DotState::NeedsYou, p)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(theme::XS)
                        .child(
                            div()
                                .w_full()
                                .line_height(px(20.))
                                .text_size(theme::MESSAGE)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.ink)
                                .child(title),
                        )
                        .children(core_words::whose(&one.asks).map(|whose| text(whose.into())))
                        .child(text(core_words::STAYS.into()))
                        .child(text(core_words::FOR_ALL.into())),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .justify_end()
                .gap(theme::SM)
                .child(button("not-now", core_words::NOT_NOW, false))
                .child(button("allow", core_words::ALLOW, true).primary().loading(shown.busy)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::workspace::Core;

    #[test]
    fn there_is_one_card_for_a_workspace_and_none_once_it_was_decided() {
        let shop = |open: Option<bool>, names: &[&str]| Workspace {
            id: "w_shop".into(),
            name: "shop".into(),
            core: Some(Core {
                open,
                asks: names
                    .iter()
                    .map(|name| CoreAsk {
                        member: name.to_lowercase(),
                        name: name.to_string(),
                    })
                    .collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let one = asking(&shop(None, &["Tomo", "Saraa"])).unwrap();
        assert_eq!((one.name.as_str(), one.asks.len()), ("shop", 2));
        assert_eq!(asking(&shop(None, &[])), None);
        assert_eq!(asking(&shop(Some(false), &["Tomo"])), None);
        assert_eq!(asking(&Workspace::default()), None, "nothing is connected here");
    }

    #[test]
    fn two_cards_stand_on_a_page_and_the_others_are_counted() {
        assert_eq!((more(0), more(CARDS)), (None, None));
        assert_eq!(
            more(CARDS + 1).as_deref(),
            Some("The same is asked in 1 more workspace.")
        );
        assert_eq!(
            more(CARDS + 3).as_deref(),
            Some("The same is asked in 3 more workspaces.")
        );
    }
}
