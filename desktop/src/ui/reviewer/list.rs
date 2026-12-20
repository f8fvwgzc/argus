//! The list column of Code review: the reviews, newest first, of one project or of all.

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::{h_flex, v_flex};

use super::{ReviewData, claims, verdict};
use crate::api::reviewer::AgentReview;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::projects::sessions::loading_rows;
use crate::ui::projects::style;
use crate::ui::{icons, parts, widgets};

/// The reviews to choose from.
pub struct ReviewListView {
    state: Entity<AppState>,
    data: Entity<ReviewData>,
    _subscriptions: Vec<Subscription>,
}

impl ReviewListView {
    pub fn new(state: Entity<AppState>, data: Entity<ReviewData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            data,
            _subscriptions: subscriptions,
        }
    }

    fn row(&self, review: &AgentReview, named: bool, selected: bool, p: &Palette) -> AnyElement {
        let id: SharedString = review.id.clone().into();
        let state = self.state.clone();
        let mut meta = vec![state_word(review, p)];
        if named {
            meta.push(parts::badge(review.project.clone(), p));
        }
        meta.push(parts::spacer());
        let at = if review.updated_at > 0 {
            review.updated_at
        } else {
            review.created_at
        };
        meta.push(
            div()
                .flex_none()
                .child(widgets::when_short(at, widgets::unix_now()))
                .into_any_element(),
        );
        parts::list_row(
            SharedString::from(format!("review-{id}")),
            selected,
            review.title.clone(),
            meta,
            p,
        )
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.review = Some(id.clone()), cx)))
        .into_any_element()
    }
}

/// What a review says, as a dot and a word.
pub fn state_word(review: &AgentReview, p: &Palette) -> AnyElement {
    let (color, word) = match (review.state.as_str(), review.verdict.as_deref()) {
        ("running", _) => {
            return h_flex()
                .flex_none()
                .gap(theme::ICON_GAP)
                .child(style::dot(
                    SharedString::from(format!("review-dot-{}", review.id)),
                    style::Live::Working,
                    style::DOT,
                    p,
                ))
                .child("Reviewing")
                .into_any_element();
        }
        ("failed", _) => (p.bad, "Stopped on an error"),
        (_, Some(v)) => {
            let (word, color) = verdict(v, p);
            (color, word)
        }
        ("stopped", None) => (p.dim, "Stopped"),
        _ => (p.dim, "No verdict yet"),
    };
    h_flex()
        .flex_none()
        .gap(theme::ICON_GAP)
        .child(div().flex_none().size(style::DOT).rounded_full().bg(color))
        .child(word)
        .into_any_element()
}

impl Render for ReviewListView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        let open = state.place.review.clone();
        let project = state.place.review_project.clone();
        let data = self.data.read(cx);
        let reviews: Vec<&AgentReview> = data
            .reviews()
            .iter()
            .filter(|r| project.as_deref().is_none_or(|id| r.project_id == id))
            .collect();
        let name = project
            .as_ref()
            .and_then(|id| state.project(id))
            .map(|p| p.name.clone());
        let subtitle = match reviews.len() {
            0 => String::new(),
            1 => "1 review".into(),
            n => format!("{n} reviews"),
        };
        let add = {
            let state = self.state.clone();
            parts::icon_button("review-add", icons::plus(), "New review")
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.review = None, cx)))
                .into_any_element()
        };
        let body = if !reviews.is_empty() {
            let rows = reviews
                .iter()
                .map(|r| self.row(r, project.is_none(), open.as_deref() == Some(r.id.as_str()), &p));
            // Counted over every review, so only where all of them are listed.
            let totals = data.reviews.as_ref().filter(|_| project.is_none());
            let totals = totals.and_then(|r| claims::totals(&r.claim_totals)).map(|text| {
                div()
                    .id("review-claims")
                    .px(theme::LG)
                    .pt(theme::MD)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(text)
                    .tooltip(widgets::wide_tip(
                        "The files, lines and names the Reviewer wrote, looked up in the version each review is about.",
                    ))
            });
            div()
                .id("review-list")
                .size_full()
                .overflow_y_scroll()
                .child(v_flex().px(theme::SM).pb(theme::LG).children(rows).children(totals))
                .into_any_element()
        } else if data.reviews.is_none() && data.error.is_none() {
            loading_rows(&p)
        } else {
            let (title, text): (&str, SharedString) = match &data.error {
                Some(error) if data.reviews.is_none() => ("The reviews did not load", error.clone()),
                _ => (
                    "No reviews yet",
                    "Choose a pull request, two branches or two commits.".into(),
                ),
            };
            div()
                .size_full()
                .px(theme::XXL)
                .pt(px(64.))
                .child(parts::placeholder(icons::pull_request(), title, text, None, &p))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .child(parts::page_header(
                name.unwrap_or_else(|| "All reviews".into()),
                subtitle,
                vec![add],
                parts::LIST_INSET,
                &p,
            ))
            .child(div().flex_1().min_h_0().child(body))
    }
}
