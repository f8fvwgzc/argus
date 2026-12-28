//! "Post to GitHub": shows the exact text first, then posts it with the user's `gh`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::{Disableable as _, Selectable as _, WindowExt as _, h_flex, v_flex};

use super::ReviewData;
use crate::api::reviewer::{GithubDraft, review_action_path};
use crate::state::AppState;
use crate::theme;
use crate::ui::overlay::{self, Width};
use crate::ui::projects::data::{Remote, load};

/// What GitHub calls the review, and what the button says.
const EVENTS: [(&str, &str); 3] = [
    ("COMMENT", "Comment"),
    ("REQUEST_CHANGES", "Request changes"),
    ("APPROVE", "Approve"),
];

struct PostForm {
    data: Entity<ReviewData>,
    id: String,
    target: String,
    draft: Remote<GithubDraft>,
    /// `None`: what the daemon suggests.
    event: Option<&'static str>,
    cancel: FocusHandle,
}

/// Opens the dialog for a review of the pull request `target` ("#12").
pub fn open(
    state: &Entity<AppState>,
    data: &Entity<ReviewData>,
    id: &str,
    target: String,
    window: &mut Window,
    cx: &mut App,
) {
    let client = state.read(cx).client();
    let (data, id) = (data.clone(), id.to_string());
    let cancel = cx.focus_handle();
    // Else the first choice has the focus, and Return would pick it unseen.
    let first = cancel.clone();
    let form = cx.new(|cx| {
        let path = review_action_path(&id, "github");
        let mut form = PostForm {
            data,
            id,
            target,
            draft: Remote::default(),
            event: None,
            cancel,
        };
        load(&mut form, cx, client, path, |f| &mut f.draft, |_, _| {});
        form
    });
    overlay::open("Post to GitHub", Width::Large, &form, window, cx);
    window.focus(&first, cx);
}

impl PostForm {
    fn event(&self) -> &'static str {
        let suggested = self.draft.value.as_ref().map(|d| d.event.as_str());
        self.event.unwrap_or_else(|| {
            EVENTS
                .iter()
                .find(|(event, _)| suggested == Some(event))
                .map_or("COMMENT", |(event, _)| event)
        })
    }
}

impl Render for PostForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let mono = theme::mono(cx);
        let event = self.event();
        let body = match (&self.draft.value, &self.draft.error) {
            (Some(draft), _) => v_flex()
                .gap(theme::MD)
                .child(div().child(SharedString::from(draft.body.clone())))
                .children(draft.comments.iter().map(|c| {
                    v_flex()
                        .gap(px(4.))
                        .pt(px(10.))
                        .border_t_1()
                        .border_color(p.hairline)
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(theme::MONO)
                                .text_color(p.dim)
                                .child(format!("{}:{}", c.path, c.line)),
                        )
                        .child(SharedString::from(c.body.clone()))
                }))
                .into_any_element(),
            (None, Some(error)) => div()
                .text_color(p.bad)
                .child(format!("The text could not be made: {error}"))
                .into_any_element(),
            (None, None) => v_flex()
                .gap(px(10.))
                .children((0..4).map(|i| Skeleton::new().w(px(520. - 60. * i as f32)).h(px(13.))))
                .into_any_element(),
        };
        let ready = self.draft.value.is_some();
        let text = v_flex()
            .gap(theme::MD)
            .child(div().text_size(theme::CAPTION).text_color(p.dim).child(format!(
                "Everyone who can see {} will see this, under your GitHub name.",
                self.target
            )))
            .child(
                div()
                    .id("github-text")
                    .max_h(px(380.))
                    .overflow_y_scroll()
                    .p(theme::LG)
                    .rounded(theme::RADIUS_ROW)
                    .text_size(theme::MESSAGE)
                    .border_1()
                    .border_color(p.hairline)
                    .child(body),
            );
        // How it is posted is chosen at the left; the two buttons stand at the right.
        let foot = overlay::foot()
            .child(
                h_flex()
                    .gap(theme::ICON_GAP)
                    .child(div().pr(theme::XS).font_weight(FontWeight::MEDIUM).child("As"))
                    .children(EVENTS.map(|(value, label)| {
                        overlay::button(value, label)
                            .ghost()
                            .selected(event == value)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.event = Some(value);
                                cx.notify();
                            }))
                    })),
            )
            .child(overlay::gap())
            .child(
                overlay::button("github-cancel", "Cancel")
                    .track_focus(&self.cancel)
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                overlay::button("github-post", "Post")
                    .primary()
                    .disabled(!ready)
                    .when(ready, |b| {
                        b.on_click(cx.listener(move |this, _, window, cx| {
                            let id = this.id.clone();
                            this.data.update(cx, |data, cx| data.post_to_github(&id, event, cx));
                            window.close_dialog(cx);
                        }))
                    }),
            );
        overlay::inside(text, foot, window)
    }
}
