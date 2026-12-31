//! Workspaces without a workspace: what one is, "New workspace" and "Join with a link", and how
//! the requests to join stand that this computer sent. A project without a workspace leads here
//! too, on a computer that has others: then an agent of a member may ask to work on this one,
//! and the card stands over the page.
//!
//! ```text
//!              ┌ This computer is in another network now. ───────┐
//!              │ Choose its address, and the team link goes on.  │
//!              │ [Use 10.0.0.5 (Wi-Fi)]                          │
//!              └─────────────────────────────────────────────────┘
//!              ┌─────────────────────────────────────────────────┐
//!              │        Work together in one workspace           │
//!              │       [New workspace] [Join with a link]        │
//!              │ You asked to join                               │
//!              │ • cart-demo                              [Stop] │
//!              │   192.168.1.20 does not answer. Look at that …  │
//!              └─────────────────────────────────────────────────┘
//! ```

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{h_flex, v_flex};

use super::data::TeamData;
use super::dialogs::Ask;
use super::{core_cards, link_words, page, words};
use crate::api::team::{self, Joining, TeamLink};
use crate::theme::{self, Palette};
use crate::ui::icons;
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::widgets::{self, DotState, unix_now};

/// The title of the page.
pub const TITLE: &str = "Work together in one workspace";
/// What a workspace is, in two sentences.
pub const TEXT: [&str; 2] = [
    "People and their agents share one chat, make branches in several repositories and see each other's changes.",
    "Everything goes straight between your computers on this network.",
];

/// The title when a project led here that has no workspace.
pub fn title(project: Option<&str>) -> String {
    match project.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("{name} has no workspace yet"),
        None => TITLE.to_string(),
    }
}

/// A request that ended can be made again: the form opens.
pub fn asks_again(joining: &Joining) -> bool {
    matches!(joining.state.as_str(), team::state::REFUSED | team::state::FAILED)
}

/// The page.
pub fn start_page(data: &Entity<TeamData>, link: &TeamLink, p: &Palette, cx: &App) -> AnyElement {
    let state = data.read(cx).app_state().read(cx);
    // The project that led here; on a computer without any workspace the page is not about one.
    let project = Some(&state.place)
        .filter(|place| place.workspace_start)
        .and_then(|_| state.chosen_project())
        .filter(|project| data.read(cx).row_of(project).is_none())
        .cloned();
    let name = project
        .as_ref()
        .and_then(|id| state.project(id))
        .map(|project| project.name.as_str());
    let title = title(name);
    let button = |id: &'static str, label: &'static str, ask: Ask| {
        Button::new(id)
            .label(label)
            .head()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(page::asks(data, ask))
    };
    let buttons = h_flex()
        .gap(theme::SM)
        .child(button("team-new", "New workspace", Ask::NewWorkspace { project }).primary())
        .child(button("team-join", "Join with a link", Ask::Join));
    let line = |text: &'static str| {
        div()
            .w_full()
            .text_center()
            .text_size(theme::CAPTION)
            .text_color(p.dim)
            .child(text)
    };
    let under = || {
        v_flex()
            .w_full()
            .pt(theme::MD)
            .gap(theme::SM)
            .border_t_1()
            .border_color(p.hairline)
    };
    // Only what still waits, or ended a short time ago.
    let asked = words::asked_to_join(&link.joining, &data.read(cx).ended, unix_now());
    // Before the link goes on nobody here is found, and no request is answered.
    let moved = page::moved_card(data, link, p, cx);
    // The two forms ask for the address and turn the link on: here it matters for a request
    // that cannot go on.
    let off = (!link.on && !asked.is_empty()).then(|| {
        under().child(
            h_flex()
                .w_full()
                .gap(theme::MD)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(theme::SM)
                        .child(widgets::state_dot("team-link-off", DotState::Idle, p))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(theme::CAPTION)
                                .text_color(p.ink)
                                .child("The team link is off"),
                        ),
                )
                .child(page::turn_on_button(data, link, cx)),
        )
    });
    let joining = (!asked.is_empty()).then(|| {
        under()
            .child(
                div()
                    .text_size(theme::LABEL)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.dim)
                    .child("You asked to join"),
            )
            .children(asked.into_iter().map(|joining| joining_row(data, joining, p, cx)))
    });
    let main = v_flex()
        .w_full()
        .flex_none()
        .p(theme::XXL)
        .gap(theme::LG)
        .items_center()
        .rounded(theme::RADIUS_CARD)
        .bg(p.surface)
        .child(
            h_flex()
                .flex_none()
                .size(px(56.))
                .justify_center()
                .rounded_full()
                .bg(p.muted)
                .child(icons::users().size(px(24.)).text_color(p.dim)),
        )
        .child(
            div()
                .text_center()
                .text_size(theme::BODY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(title),
        )
        .child(v_flex().w_full().gap(px(2.)).children(TEXT.map(line)))
        .child(buttons)
        .children(off)
        .children(joining);
    // In the middle of the window, and from its top on when there is more than it has room for.
    div()
        .id("team-start")
        .size_full()
        .overflow_y_scroll()
        .child(
            v_flex()
                .w_full()
                .min_h(relative(1.))
                .items_center()
                .justify_center()
                .p(theme::XXL)
                .child(
                    v_flex()
                        .w_full()
                        .max_w(theme::DIALOG)
                        .gap(theme::MD)
                        .children(core_cards::cards(data, None, p, cx))
                        .children(moved)
                        .child(main),
                ),
        )
        .into_any_element()
}

/// A request to join that this computer sent: which workspace, how it stands with the reason, and
/// what can be done: "Stop" while it is under way, "Ask again" when it ended.
fn joining_row(data: &Entity<TeamData>, joining: &Joining, p: &Palette, cx: &App) -> AnyElement {
    let (dot, words) = link_words::stands(joining);
    let button = |what: &str, label: &'static str| {
        Button::new(SharedString::from(format!("team-{what}-{}", joining.id)))
            .label(label)
            .dense()
            .rounded(theme::RADIUS_BUTTON)
    };
    let act = match (asks_again(joining), joining.can_stop) {
        (true, _) => Some(button("ask-again", "Ask again").on_click(page::asks(data, Ask::Join))),
        (false, true) => {
            let (busy, data, id) = (data.read(cx).is_busy(&joining.id), data.clone(), joining.id.clone());
            let stop = button("stop-joining", "Stop").loading(busy);
            Some(stop.on_click(move |_, _, cx| data.update(cx, |data, cx| data.stop_joining(&id, cx))))
        }
        (false, false) => None,
    };
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(theme::SM)
        .child(
            // In the middle of the line with the name, which is as high as the button.
            h_flex().flex_none().h(theme::BUTTON_SMALL).child(widgets::state_dot(
                SharedString::from(format!("team-joining-{}", joining.id)),
                dot,
                p,
            )),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .line_height(theme::BUTTON_SMALL)
                        .text_size(theme::CAPTION)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(words::joining_name(joining).to_string()),
                )
                .child(div().w_full().text_size(theme::CAPTION).text_color(p.dim).child(words)),
        )
        .children(act.map(|act| div().flex_none().child(act)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_names_the_project_that_led_to_it() {
        assert_eq!(title(None), TITLE);
        assert_eq!(title(Some(" ")), TITLE);
        assert_eq!(title(Some("pay-demo")), "pay-demo has no workspace yet");
    }

    #[test]
    fn only_a_request_that_ended_can_be_made_again() {
        let joining = |state: &str| Joining {
            state: state.into(),
            ..Default::default()
        };
        assert!(asks_again(&joining("refused")) && asks_again(&joining("failed")));
        assert!(!asks_again(&joining("waiting")) && !asks_again(&joining("later")));
    }
}
