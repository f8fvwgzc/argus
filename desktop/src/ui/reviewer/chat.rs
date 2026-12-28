//! One review: a header with what was decided, the agent's steps, its findings and the messages,
//! and a box to ask it anything about the change.
//!
//! The steps come from `GET reviews/<id>?after=`; a step that still runs is asked for again until
//! it is done. Findings are rows of the chat that open to their explanation and their fix, with
//! Accept and Dismiss: the reason of a dismissal is what the agent remembers next time.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    div, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_component::text::TextViewState;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};

use super::list::state_word;
use super::{ReviewData, checks, claims, github, severity, verdict};
use crate::api::ApiError;
use crate::api::providers::{Use, provider_name};
use crate::api::reviewer::{AgentReview, Finding, ReviewDetail, ReviewItem, review_after_path, review_path};
use crate::state::{AppState, SettingsPage};
use crate::theme::{self, Palette};
use crate::ui::chat::{ChatView, code_box, column, words};
use crate::ui::composer::{Drafts, Unsent};
use crate::ui::projects::data::get;
use crate::ui::projects::style;
use crate::ui::transcript::{sentence, skeleton};
use crate::ui::{composer, icons, items, parts, providers, reader, widgets};

/// How often a running review is asked for news.
const EVERY: Duration = Duration::from_millis(800);

/// The parsed texts of an opened finding.
struct FindingText {
    body: Entity<TextViewState>,
    fix: Option<Entity<TextViewState>>,
}

/// The chat of the open review.
pub struct ReviewChatView {
    state: Entity<AppState>,
    data: Entity<ReviewData>,
    id: Option<SharedString>,
    items: Vec<ReviewItem>,
    loaded: bool,
    error: Option<SharedString>,
    chat: Entity<ChatView>,
    open: HashSet<String>,
    texts: HashMap<String, FindingText>,
    /// The finding whose dismissal asks for a reason.
    dismissing: Option<String>,
    reason: Entity<InputState>,
    message: Entity<TextareaState>,
    /// What was written to other reviews.
    drafts: Drafts,
    was_running: bool,
    _poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ReviewChatView {
    pub fn new(state: Entity<AppState>, data: Entity<ReviewData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let chat = cx.new(ChatView::new);
        let view = cx.entity().downgrade();
        chat.update(cx, |chat, _| {
            chat.set_custom(move |seq, window, cx| {
                view.upgrade()
                    .and_then(|view| render_custom(&view, seq, window, cx))
                    .unwrap_or_else(|| div().into_any_element())
            });
        });
        let reason = cx.new(|cx| InputState::new(window, cx).placeholder("Why? The reviewer remembers it."));
        let message = composer::input("Ask about this change", window, cx);
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe(&data, |this: &mut Self, _, cx| this.news(cx)),
            cx.subscribe_in(&data, window, |this, _, unsent: &Unsent, window, cx| {
                let Some(review) = unsent.to.clone() else { return };
                if this.id.as_ref() == Some(&review) {
                    unsent.give_back(&this.message, window, cx);
                } else {
                    this.drafts.keep(review, &unsent.text);
                }
            }),
            cx.subscribe_in(
                &message,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(&reason, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.dismiss(window, cx);
                }
            }),
        ];
        let mut view = Self {
            state,
            data,
            id: None,
            items: Vec::new(),
            loaded: false,
            error: None,
            chat,
            open: HashSet::new(),
            texts: HashMap::new(),
            dismissing: None,
            reason,
            message,
            drafts: Drafts::default(),
            was_running: false,
            _poll: None,
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    fn review<'a>(&self, cx: &'a App) -> Option<&'a AgentReview> {
        self.data.read(cx).review(self.id.as_ref()?)
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let visible = state.shows_reviews();
        let id = state.place.review.clone();
        if !visible {
            self._poll = None;
            return;
        }
        if id != self.id {
            let before = std::mem::replace(&mut self.id, id);
            self.drafts
                .switch(&self.message, (before, self.id.as_ref()), window, cx);
            self.items.clear();
            self.texts.clear();
            self.open.clear();
            self.loaded = false;
            self.error = None;
            self.dismissing = None;
            self.was_running = false;
            self._poll = None;
            self.chat.update(cx, |chat, cx| chat.clear(cx));
        }
        if self.id.is_some()
            && self._poll.is_none()
            && (!self.loaded || self.review(cx).is_some_and(|r| r.is_running()))
        {
            self.poll(cx);
        }
        cx.notify();
    }

    /// The list answered: a review that started to run again is followed.
    fn news(&mut self, cx: &mut Context<Self>) {
        let running = self.review(cx).is_some_and(AgentReview::is_running);
        if running && !self.was_running && self._poll.is_none() && self.state.read(cx).main_window_visible {
            self.poll(cx);
        }
        self.was_running = running;
        self.show(cx);
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let client = self.state.read(cx).client();
        self._poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok(after) = weak.read_with(cx, |this, _| this.items.last().map(|i| i.seq)) else {
                    return;
                };
                let client = client.clone();
                let path = match after {
                    Some(seq) => review_after_path(&id, seq),
                    None => review_path(&id),
                };
                let answer = cx
                    .background_spawn(async move { get::<ReviewDetail>(&client, &path) })
                    .await;
                let go_on = weak.update(cx, |this, cx| {
                    let go_on = this.apply(answer, cx);
                    if !go_on {
                        this._poll = None;
                    }
                    go_on
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(EVERY).await;
            }
        }));
    }

    /// Takes an answer; true while more can come.
    fn apply(&mut self, answer: Result<ReviewDetail, ApiError>, cx: &mut Context<Self>) -> bool {
        match answer {
            Ok(ReviewDetail { review, items: news }) => {
                self.error = None;
                self.loaded = true;
                let running = review.is_running();
                items::merge(&mut self.items, news);
                self.data.update(cx, |data, cx| data.put(review, cx));
                self.show(cx);
                running || self.items.iter().any(|i| i.running)
            }
            Err(error) => {
                let gone = matches!(error, ApiError::Status { status: 404, .. });
                self.error = Some(if gone {
                    "This review was deleted.".into()
                } else {
                    error.to_string().into()
                });
                cx.notify();
                !gone
            }
        }
    }

    /// Hands the rows to the chat.
    fn show(&mut self, cx: &mut Context<Self>) {
        let review = self.review(cx).cloned().unwrap_or_default();
        let blocks = items::blocks(&self.items, |item| {
            if item.kind == "verdict" {
                return Some(verdict_version(&review));
            }
            let finding = review.findings.iter().find(|f| f.id == item.text)?;
            Some(version(
                finding,
                self.open.contains(&finding.id),
                self.dismissing.as_ref() == Some(&finding.id),
            ))
        });
        let running = self.items.iter().any(|i| i.running);
        self.chat.update(cx, |chat, cx| {
            chat.set_blocks(blocks, cx);
            if running {
                cx.notify();
            }
        });
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = composer::text(&self.message, cx);
        let Some(id) = self.id.clone() else { return };
        if text.is_empty() || self.review(cx).is_none_or(AgentReview::is_running) {
            return;
        }
        composer::clear(&self.message, window, cx);
        self.data.update(cx, |data, cx| data.message(&id, text, cx));
        self.chat.update(cx, |chat, cx| chat.follow(cx));
    }

    // ---------------------------------------------------------------- findings

    fn toggle(&mut self, finding: &Finding, cx: &mut Context<Self>) {
        if !self.open.remove(&finding.id) {
            self.open.insert(finding.id.clone());
            self.texts.entry(finding.id.clone()).or_insert_with(|| FindingText {
                body: cx.new(|cx| TextViewState::markdown(&finding.body, cx)),
                fix: (!finding.fix.trim().is_empty()).then(|| cx.new(|cx| TextViewState::markdown(&finding.fix, cx))),
            });
        }
        self.show(cx);
    }

    fn set_finding(&mut self, finding: &str, state: &'static str, reason: String, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        self.data
            .update(cx, |data, cx| data.set_finding(&id, finding, state, reason, cx));
    }

    /// Asks for the reason, in the row.
    fn ask_reason(&mut self, finding: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dismissing = Some(finding.to_string());
        self.reason.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.show(cx);
    }

    fn dismiss(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(finding) = self.dismissing.take() else { return };
        let reason = self.reason.read(cx).value().trim().to_string();
        self.set_finding(&finding, "dismissed", reason, cx);
        self.show(cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, id) = (view.clone(), id.clone());
            alert
                .title("Delete this review?")
                .description("Its chat and its findings are deleted. What is on GitHub stays.")
                .show_cancel(true)
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.data.update(cx, |data, cx| data.delete(&id, cx));
                        this.state.update(cx, |s, cx| s.go(|place| place.review = None, cx));
                    })
                    .ok();
                    true
                })
        });
    }

    fn finding(&self, finding: &Finding, p: &Palette, cx: &App, view: &Entity<Self>) -> AnyElement {
        let id = finding.id.clone();
        let open = self.open.contains(&id);
        let closed = finding.state != "open";
        let mono = theme::mono(cx);
        let hover = p.hover;
        let place = match finding.file.as_str() {
            "" => String::new(),
            file => format!("{}:{}", style::base_name(file), finding.line),
        };
        let head = h_flex()
            .id(SharedString::from(format!("finding-{id}")))
            .min_h(px(36.))
            .gap(theme::SM)
            .px(theme::MD)
            .rounded(theme::RADIUS_ROW)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click({
                let (view, finding) = (view.clone(), finding.clone());
                move |_, _, cx| view.update(cx, |this, cx| this.toggle(&finding, cx))
            })
            .child(if closed {
                Icon::new(if finding.state == "accepted" {
                    IconName::Check
                } else {
                    IconName::Close
                })
                .size(px(13.))
                .text_color(p.dim)
                .into_any_element()
            } else {
                div()
                    .flex_none()
                    .size(px(8.))
                    .rounded_full()
                    .bg(severity(&finding.severity, p))
                    .into_any_element()
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(theme::SM)
                    .text_size(theme::MESSAGE)
                    .font_weight(FontWeight::MEDIUM)
                    .when(closed, |s| s.text_color(p.dim).font_weight(FontWeight::NORMAL))
                    .child(finding.title.replace('`', "")),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(mono.clone())
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(place),
            )
            .child(
                icons::dense_kit(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(12.))
                .text_color(p.dim),
            );
        let mut card = v_flex()
            .w_full()
            .rounded(theme::RADIUS_ROW)
            .border_1()
            .border_color(p.hairline)
            .child(head)
            .children(claims::line(&id, finding.claims.as_ref(), p, cx).map(|line| {
                // Under the title, which starts after the dot.
                div()
                    .w_full()
                    .pl(theme::MD + px(8.) + theme::SM)
                    .pr(theme::MD)
                    .pb(theme::SM)
                    .child(line)
            }));
        if let Some(texts) = self.texts.get(&id).filter(|_| open) {
            card = card.child(self.finding_body(finding, texts, mono, p, view));
        }
        card.into_any_element()
    }

    fn finding_body(
        &self,
        finding: &Finding,
        texts: &FindingText,
        mono: SharedString,
        p: &Palette,
        view: &Entity<Self>,
    ) -> AnyElement {
        let id = finding.id.clone();
        let facts = [
            sentence(&finding.severity),
            finding.kind.clone(),
            match finding.confidence.as_str() {
                "verified" => "checked in the code".into(),
                "likely" => "likely, not fully checked".into(),
                "guess" => "a guess".into(),
                other => other.to_string(),
            },
            match finding.file.is_empty() {
                true => String::new(),
                false if finding.side == "old" => format!("{} (removed line)", finding.file),
                false => finding.file.clone(),
            },
        ];
        let facts: Vec<String> = facts.into_iter().filter(|f| !f.is_empty()).collect();
        let act = |name: &'static str, label: &'static str, state: &'static str| {
            let (view, id) = (view.clone(), id.clone());
            Button::new(SharedString::from(format!("{name}-{id}")))
                .label(label)
                .small()
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.set_finding(&id, state, String::new(), cx));
                })
        };
        let dismissing = self.dismissing.as_ref() == Some(&id);
        let actions = if dismissing {
            let confirm = view.clone();
            h_flex()
                .gap(px(8.))
                .child(div().flex_1().child(Input::new(&self.reason).small()))
                .child(
                    Button::new(SharedString::from(format!("dismiss-ok-{id}")))
                        .label("Dismiss")
                        .small()
                        .on_click(move |_, window, cx| confirm.update(cx, |this, cx| this.dismiss(window, cx))),
                )
                .child({
                    let view = view.clone();
                    Button::new(SharedString::from(format!("dismiss-no-{id}")))
                        .label("Cancel")
                        .ghost()
                        .small()
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                this.dismissing = None;
                                this.show(cx);
                            });
                        })
                })
        } else if finding.state == "open" {
            h_flex().gap(px(8.)).child(act("accept", "Accept", "accepted")).child({
                let (view, id) = (view.clone(), id.clone());
                Button::new(SharedString::from(format!("dismiss-{id}")))
                    .label("Dismiss…")
                    .ghost()
                    .small()
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.ask_reason(&id, window, cx));
                    })
            })
        } else {
            let word = match (finding.state.as_str(), finding.reason.as_str()) {
                ("accepted", _) => "Accepted".to_string(),
                (_, "") => "Dismissed".to_string(),
                (_, reason) => format!("Dismissed: {reason}"),
            };
            h_flex()
                .gap(px(8.))
                .child(div().min_w_0().text_size(theme::CAPTION).text_color(p.dim).child(word))
                .child(act("reopen", "Reopen", "open").ghost())
        };
        v_flex()
            .px(theme::MD)
            .pb(theme::MD)
            .gap(theme::MD)
            .child(div().text_size(theme::LABEL).text_color(p.dim).child(facts.join(" · ")))
            .when(!finding.quote.trim().is_empty(), |s| {
                s.child(code_box(
                    SharedString::from(format!("quote-{id}")),
                    finding.quote.clone().into(),
                    mono,
                    p,
                ))
            })
            .child(words(&texts.body))
            .children(texts.fix.as_ref().map(|fix| {
                v_flex()
                    .gap(theme::XS)
                    .child(
                        div()
                            .text_size(theme::CAPTION)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("How to fix it"),
                    )
                    .child(words(fix))
            }))
            .child(actions)
            .into_any_element()
    }

    // ---------------------------------------------------------------- header and composer

    fn header(&self, review: &AgentReview, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        // One line: what has no room in a narrow window wraps out of sight, the project first.
        let state = h_flex()
            .flex_1()
            .min_w_0()
            .h(theme::XXL)
            .flex_wrap()
            .overflow_hidden()
            .gap_x(theme::ICON_GAP)
            .child(
                h_flex()
                    .flex_none()
                    .h_full()
                    .gap(theme::ICON_GAP)
                    .text_color(p.ink)
                    .font_weight(FontWeight::MEDIUM)
                    .child(icons::pull_request().size(px(15.)).text_color(p.dim))
                    .child(state_word(review, p)),
            )
            .children(checks(&review.stage.checks, p).map(|(word, color)| {
                h_flex()
                    .flex_none()
                    .h_full()
                    .gap(theme::ICON_GAP)
                    .child(div().flex_none().size(style::DOT).rounded_full().bg(color))
                    .child(word)
            }))
            .when(!review.project.is_empty(), |s| {
                let (id, name) = (review.project_id.clone(), review.project.clone());
                let badge = reader::project_badge(id.into(), name.into(), &self.state, p);
                // Straight in the line: the badge may take half of what it stands in, and in a
                // box of its own, only as wide as itself, its name was cut to half.
                s.child(badge)
            });
        let lead = vec![state.into_any_element()];

        let mut facts: Vec<String> = Vec::new();
        let target = review.target.label();
        // The title of two branches or of commits already is the target.
        if target != review.title {
            facts.push(target.clone());
        }
        if review.files > 0 {
            facts.push(match review.files {
                1 => "1 file".into(),
                n => format!("{n} files"),
            });
        }
        if review.stage.merged {
            facts.push("merged".into());
        }
        if let Some(place) = review.stage.deployed.as_deref().filter(|d| !d.is_empty()) {
            facts.push(format!("live in {place}"));
        }
        if !review.skipped.is_empty() {
            facts.push(match review.skipped.len() {
                1 => "1 file not read".into(),
                n => format!("{n} files not read"),
            });
        }
        let skipped = review
            .skipped
            .iter()
            .map(|s| format!("{}: {}", s.path, s.reason))
            .collect::<Vec<_>>()
            .join("\n");
        let model = (!review.model.is_empty()).then(|| {
            let pick = Use {
                provider: review.provider.clone(),
                model: review.model.clone(),
                effort: review.effort.clone(),
            };
            let label = providers::words::label(self.data.read(cx).providers.read(cx).list(), &pick);
            let text = match provider_name(&review.provider) {
                "" => label,
                who => format!("{who} · {label}"),
            };
            parts::outline_badge(text, p.model)
        });
        let mut meta = vec![
            h_flex()
                .min_w_0()
                .gap(theme::SM)
                .children(model)
                .child(
                    div()
                        .id("review-facts")
                        .min_w_0()
                        .truncate()
                        .child(facts.join(" · "))
                        .when(!skipped.is_empty(), |s| {
                            s.tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(skipped.clone()).build(window, cx)
                            })
                        }),
                )
                .when(review.additions + review.deletions > 0, |s| {
                    s.child(div().text_color(p.success).child(format!("+{}", review.additions)))
                        .child(div().text_color(p.bad).child(format!("−{}", review.deletions)))
                })
                .into_any_element(),
        ];
        if review.created_at > 0 {
            let mut dates = format!("Created {}", widgets::when_long(review.created_at));
            if review.updated_at > review.created_at {
                dates = format!("{dates} · Updated {}", widgets::when_long(review.updated_at));
            }
            meta.push(reader::fact("review-dates", icons::dense::calendar(), dates));
        }

        let can_post = review.target.kind == "pr" && !review.is_running() && review.verdict.is_some();
        let mut actions = Vec::new();
        match review.posted_url.clone().filter(|u| u.starts_with("https://")) {
            Some(url) => actions.push(
                Button::new("review-on-github")
                    .label("GitHub")
                    .tooltip("Open the posted review")
                    .icon(icons::dense_kit(IconName::ExternalLink).size(px(12.)))
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .into_any_element(),
            ),
            None if can_post => {
                let (state, data, id) = (self.state.clone(), self.data.clone(), review.id.clone());
                actions.push(
                    Button::new("review-post")
                        // The whole name: three dots after one word read as a name that was cut.
                        .label("Post to GitHub")
                        .tooltip("Shows the text first, then posts it with your gh")
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(move |_, window, cx| github::open(&state, &data, &id, target.clone(), window, cx))
                        .into_any_element(),
                );
            }
            None => {}
        }
        actions.push(
            parts::icon_button("review-delete", icons::trash(), "Delete the review")
                .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx)))
                .into_any_element(),
        );
        parts::ReaderHeader {
            id: "review-header",
            lead,
            actions,
            title: parts::reader_title(review.title.clone()),
            meta,
        }
        .build(p)
        .into_any_element()
    }

    fn message_box(&self, review: &AgentReview, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let running = review.is_running();
        let tokens = &review.tokens;
        let mut note = Vec::new();
        if tokens.input > 0 {
            note.push(format!("{} tokens", style::compact(tokens.input + tokens.output)));
            note.push(format!("{} cached", widgets::pct(tokens.cached, tokens.input)));
        }
        let state = self.state.clone();
        let gear = Button::new("review-settings")
            .icon(icons::settings().size(px(14.)).text_color(p.dim))
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .tooltip("Token limit and GitHub")
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_settings(SettingsPage::Review, cx)))
            .into_any_element();
        let act = if running {
            let (data, id) = (self.data.clone(), review.id.clone());
            composer::stop_button("review-stop", move |cx| data.update(cx, |data, cx| data.stop(&id, cx)))
        } else {
            Button::new("review-send")
                .label("Send")
                .primary()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(composer::text(&self.message, cx).is_empty())
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };
        composer::composer(
            &self.message,
            (!note.is_empty()).then(|| note.join(" · ").into()),
            Vec::new(),
            vec![gear, act.into_any_element()],
            p,
        )
    }
}

/// A row the chat leaves to this view: a finding, or the verdict.
fn render_custom(view: &Entity<ReviewChatView>, seq: u64, _window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let p = theme::palette(cx);
    let this = view.read(cx);
    let item = this.items.iter().find(|i| i.seq.max(0) as u64 == seq)?;
    if item.kind == "verdict" {
        let (word, color) = verdict(item.args.as_deref().unwrap_or_default(), &p);
        // What was looked up belongs to the review as it is now: to its last verdict.
        let last = this.items.iter().rfind(|i| i.kind == "verdict");
        let review = this
            .review(cx)
            .filter(|_| last.is_some_and(|last| last.seq == item.seq));
        return Some(
            v_flex()
                .w_full()
                .gap(theme::XS)
                .child(
                    h_flex()
                        .gap(theme::SM)
                        .child(div().size(px(8.)).rounded_full().bg(color))
                        .child(
                            div()
                                .text_size(theme::HEADING)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(word),
                        ),
                )
                .children(review.and_then(claims::checked).map(|(text, meaning)| {
                    div()
                        .id("claims-checked")
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child(text)
                        .tooltip(widgets::wide_tip(meaning))
                }))
                .children(review.and_then(|r| claims::line("summary", r.claims.as_ref(), &p, cx)))
                .into_any_element(),
        );
    }
    let finding = this.review(cx)?.findings.iter().find(|f| f.id == item.text)?;
    Some(this.finding(finding, &p, cx, view))
}

/// Changes when a finding's row looks different.
fn version(finding: &Finding, open: bool, dismissing: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    (&finding.state, &finding.reason, &finding.title, open, dismissing).hash(&mut hasher);
    // They are looked up after the finding was written down.
    claims::look(finding.claims.as_ref()).hash(&mut hasher);
    hasher.finish()
}

/// Changes when the row of the verdict looks different.
fn verdict_version(review: &AgentReview) -> u64 {
    let mut hasher = DefaultHasher::new();
    claims::checked(review).hash(&mut hasher);
    claims::look(review.claims.as_ref()).hash(&mut hasher);
    hasher.finish()
}

impl Render for ReviewChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(review) = self.review(cx).cloned() else {
            return match &self.error {
                Some(error) => parts::empty_card(
                    icons::pull_request(),
                    "The review did not load",
                    error.clone(),
                    None,
                    &p,
                ),
                None => div().size_full().bg(p.surface).child(skeleton()).into_any_element(),
            };
        };
        let header = self.header(&review, &p, cx);
        let message_box = self.message_box(&review, &p, cx);
        let problem = self
            .error
            .clone()
            .or_else(|| review.error.clone().filter(|e| !e.is_empty()).map(SharedString::from));
        v_flex()
            .size_full()
            .bg(p.surface)
            .child(header)
            .child(div().flex_1().min_h_0().child(if self.chat.read(cx).is_empty() {
                skeleton()
            } else {
                self.chat.clone().into_any_element()
            }))
            .children(
                problem.map(|text| column(div().pb(px(8.)).text_size(theme::LABEL).text_color(p.bad).child(text))),
            )
            .child(message_box)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::reviewer::{Claims, NotFound};

    #[test]
    fn a_row_changes_when_the_finding_does() {
        let finding = Finding::default();
        let accepted = Finding {
            state: "accepted".into(),
            ..Default::default()
        };
        assert_eq!(version(&finding, false, false), version(&finding, false, false));
        assert_ne!(version(&finding, false, false), version(&finding, true, false));
        assert_ne!(version(&finding, false, false), version(&accepted, false, false));
    }

    #[test]
    fn a_row_changes_when_its_names_were_looked_up() {
        let finding = Finding::default();
        let missing = |name: &str| Finding {
            claims: Some(Claims {
                checked: 1,
                not_found: vec![NotFound {
                    text: name.into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let a = version(&missing("a"), false, false);
        assert_ne!(version(&finding, false, false), a);
        assert_ne!(version(&missing("b"), false, false), a);
    }
}
