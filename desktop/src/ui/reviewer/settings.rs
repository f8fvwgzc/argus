//! Settings, Code review page: which model reviews, how much a review may use, and the GitHub CLI.
//! Keys and models are on the AI providers page.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState, NumberInput};
use gpui_component::{Sizable as _, WindowExt as _, h_flex, v_flex};

use super::ReviewData;
use super::data::LimitSaved;
use crate::api::providers::Route;
use crate::api::reviewer::ReviewerStatus;
use crate::state::AppState;
use crate::theme;
use crate::ui::folders::notification;
use crate::ui::icons;
use crate::ui::providers::settings_button;
use crate::ui::settings::{budget_value, group, setting_row};
use crate::ui::widgets::{self, DotState, Tone};

/// What reviews, and why; or what is missing for it.
fn reviewer_line(route: &Route) -> String {
    if let Some(error) = &route.error {
        return error.replace('`', "");
    }
    let model = [route.provider.as_str(), &route.label]
        .into_iter()
        .filter(|s| !s.is_empty());
    let model = model.collect::<Vec<_>>().join(" · ");
    let all = [
        model.as_str(),
        &route.why,
        "You can choose another one for each review.",
    ];
    all.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(". ")
}

/// The Code review page of Settings.
pub struct ReviewSettings {
    state: Entity<AppState>,
    data: Entity<ReviewData>,
    limit: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl ReviewSettings {
    pub fn new(state: Entity<AppState>, data: Entity<ReviewData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let limit = cx.new(|cx| InputState::new(window, cx).step(100_000.).min(10_000.));
        let subscriptions = vec![
            cx.observe_in(&data, window, |this, _, window, cx| this.fill(window, cx)),
            cx.subscribe_in(&data, window, |_, _, LimitSaved(saved), window, cx| {
                let note = match saved {
                    Ok(()) => notification("Saved.", Tone::Ok),
                    Err(why) => notification(why.clone(), Tone::Bad),
                };
                window.push_notification(note, cx);
            }),
            cx.subscribe(&limit, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_limit(cx);
                }
            }),
        ];
        let mut view = Self {
            state,
            data,
            limit,
            _subscriptions: subscriptions,
        };
        view.fill(window, cx);
        view
    }

    /// Shows the limit the daemon has, except while it is being typed.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(status) = self.data.read(cx).status.value.clone() {
            let text = status.max_tokens.to_string();
            let focused = self.limit.read(cx).focus_handle(cx).is_focused(window);
            if !focused && self.limit.read(cx).value() != text {
                self.limit.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
        cx.notify();
    }

    fn save_limit(&mut self, cx: &mut Context<Self>) {
        let limit = budget_value(&self.limit.read(cx).value());
        self.data.update(cx, |d, cx| d.save_limit(limit, cx));
    }

    fn agent_group(&self, status: &ReviewerStatus, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let limit = h_flex()
            .gap(theme::SM)
            .child(NumberInput::new(&self.limit).small().w(px(160.)))
            .child(
                Button::new("review-limit-save")
                    .label("Save")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(cx.listener(|this, _, _, cx| this.save_limit(cx))),
            )
            .into_any_element();
        group(
            None,
            vec![
                setting_row(
                    "Model",
                    Some(reviewer_line(&status.route).into()),
                    settings_button("review-settings-providers", &self.state).into_any_element(),
                    &p,
                ),
                setting_row(
                    "Token limit of a review",
                    Some("Input and output together. A review stops when it reaches this.".into()),
                    limit,
                    &p,
                ),
            ],
            &p,
        )
    }

    fn github_group(&self, status: &ReviewerStatus, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let (dot, word, hint): (DotState, SharedString, SharedString) = match (&status.gh.path, &status.gh.login) {
            (Some(_), Some(login)) => (
                DotState::Up,
                format!("Signed in as {login}").into(),
                "Argus lists and reads pull requests with the gh command and posts a review only when you press Post."
                    .into(),
            ),
            (Some(_), None) => (
                DotState::Idle,
                "Not signed in".into(),
                "Run gh auth login in a terminal, then check again. Branches and commits work without it.".into(),
            ),
            (None, _) => (
                DotState::Idle,
                "Not installed".into(),
                "Install it with brew install gh to review pull requests. Branches and commits work without it.".into(),
            ),
        };
        let loading = self.data.read(cx).status.loading;
        let state = h_flex()
            .gap(theme::SM)
            .child(widgets::state_dot("review-gh-dot", dot, &p))
            .child(div().child(word))
            .child(
                Button::new("review-gh-check")
                    .icon(icons::refresh())
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .tooltip("Check again")
                    .loading(loading)
                    .on_click(cx.listener(|this, _, _, cx| this.data.update(cx, |d, cx| d.load_status(cx)))),
            )
            .into_any_element();
        group(
            Some("GitHub"),
            vec![setting_row("GitHub CLI", Some(hint), state, &p)],
            &p,
        )
    }
}

impl Render for ReviewSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (status, error) = {
            let status = &self.data.read(cx).status;
            (status.value.clone(), status.error.clone())
        };
        let Some(status) = status else {
            let text = error.unwrap_or_else(|| "Asking Argus for the Reviewer's settings…".into());
            return div().text_color(p.dim).child(text).into_any_element();
        };
        v_flex()
            .gap(theme::XL)
            .child(self.agent_group(&status, cx))
            .child(self.github_group(&status, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_of_reviews_is_named_with_its_reason() {
        let route = Route {
            provider: "OpenAI API".into(),
            label: "gpt-5.5 · high".into(),
            why: "The default".into(),
            ..Default::default()
        };
        assert_eq!(
            reviewer_line(&route),
            "OpenAI API · gpt-5.5 · high. The default. You can choose another one for each review."
        );
        let none = Route {
            error: Some("Nothing can review code yet. Add a key in Settings > AI providers.".into()),
            ..Default::default()
        };
        assert!(reviewer_line(&none).starts_with("Nothing can review code yet."));
    }
}
