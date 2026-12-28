//! The Reviewer's data: `GET reviews`, the agent's settings, what can be reviewed in a project,
//! and every change. Texts of reviews come from repositories and pull requests: never logged.

use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use serde_json::{Value, json};

use crate::api::projects::{ProjectDetail, project_path};
use crate::api::providers::Use;
use crate::api::reviewer::{self, AgentReview, ReviewerStatus, ReviewsResponse, Targets};
use crate::api::{ApiError, Client};
use crate::state::{AppState, SettingsPage};
use crate::ui::composer::Unsent;
use crate::ui::projects::data::{Fetch, Remote, delete, fetch, load, post};
use crate::ui::providers::ProviderData;
use crate::ui::widgets::Tone;

/// How often the list is asked for while it is shown or a review runs.
const EVERY: Duration = Duration::from_secs(2);
/// While the reviews are not on the screen and only the sidebar counts them.
const EVERY_COUNT: Duration = Duration::from_secs(15);

/// How long until the reviews are asked for again.
fn pace(running: bool, shown: bool) -> Duration {
    if running || shown { EVERY } else { EVERY_COUNT }
}

/// The reviews of every project and the agent's settings.
pub struct ReviewData {
    state: Entity<AppState>,
    pub reviews: Option<Arc<ReviewsResponse>>,
    pub error: Option<SharedString>,
    pub status: Remote<ReviewerStatus>,
    /// The same with what reviews a change of the project the start page shows.
    pub in_project: Remote<ReviewerStatus>,
    /// The models there are. Kept here, with the reviews, as Settings, the board and the reviews
    /// show the same ones.
    pub providers: Entity<ProviderData>,
    /// What can be reviewed in the project the start page shows.
    pub targets: Remote<Targets>,
    /// That project with its worktrees.
    pub project: Remote<ProjectDetail>,
    /// A review is being started.
    pub starting: bool,
    hash: u64,
    changes: u64,
    sending: usize,
    /// The reviews were on the screen the last time the place changed.
    shown: bool,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The token limit is stored, or why it is not: for the page of Settings.
pub struct LimitSaved(pub Result<(), SharedString>);

impl EventEmitter<LimitSaved> for ReviewData {}
impl EventEmitter<Unsent> for ReviewData {}

impl ReviewData {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let providers = cx.new(|cx| ProviderData::new(state.clone(), cx));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            // Another default, rule or key can change which model reviews.
            cx.observe(&providers, |this, _, cx| {
                if this.status.value.is_some() {
                    this.load_status(cx);
                }
                this.load_in_project(cx);
                cx.notify();
            }),
        ];
        let mut data = Self {
            state,
            reviews: None,
            error: None,
            status: Remote::default(),
            in_project: Remote::default(),
            providers,
            targets: Remote::default(),
            project: Remote::default(),
            starting: false,
            hash: 0,
            changes: 0,
            sending: 0,
            shown: false,
            poll: None,
            _subscriptions: subscriptions,
        };
        data.follow(cx);
        data
    }

    // ---------------------------------------------------------------- reads

    /// Newest first.
    pub fn reviews(&self) -> &[AgentReview] {
        self.reviews.as_ref().map_or(&[], |r| &r.reviews)
    }

    pub fn review(&self, id: &str) -> Option<&AgentReview> {
        self.reviews().iter().find(|r| r.id == id)
    }

    pub fn any_running(&self) -> bool {
        self.reviews().iter().any(AgentReview::is_running)
    }

    // ---------------------------------------------------------------- polling

    /// Asks while the reviews are shown, while the sidebar of Projects counts them, or while one
    /// runs, in a visible window.
    fn wanted(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        state.shows_reviews() || state.shows_project_rows() || (state.main_window_visible && self.any_running())
    }

    /// The page of Settings with the agent's settings is on the screen.
    fn status_shown(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        state.is_up() && state.settings_shown() == Some(SettingsPage::Review)
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.status_shown(cx) && self.status.value.is_none() && !self.status.loading {
            self.load_status(cx);
        }
        let shown = self.state.read(cx).shows_reviews();
        // The user arrives: the count of the sidebar may be a quarter of a minute old.
        let comes = shown && !std::mem::replace(&mut self.shown, shown);
        if !self.wanted(cx) {
            self.poll = None;
        } else if self.poll.is_none() || comes {
            self.start_poll(cx);
        }
    }

    /// Asks for the agent's settings again.
    pub fn load_status(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        load(
            self,
            cx,
            client,
            reviewer::reviewer_path().into(),
            |d| &mut d.status,
            |_, _| {},
        );
    }

    /// Asks again what reviews a change of the project the start page shows.
    fn load_in_project(&mut self, cx: &mut Context<Self>) {
        let path = self.in_project.key.clone();
        if !path.is_empty() {
            let client = self.state.read(cx).client();
            load(self, cx, client, path, |d| &mut d.in_project, |_, _| {});
        }
    }

    /// Asks what can be reviewed in `project`, and by which model.
    pub fn load_targets(&mut self, project: &str, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        let path = reviewer::reviewer_in_path(project);
        load(self, cx, client.clone(), path, |d| &mut d.in_project, |_, _| {});
        let path = reviewer::targets_path(project);
        load(self, cx, client.clone(), path, |d| &mut d.targets, |_, _| {});
        load(
            self,
            cx,
            client,
            project_path(project, false),
            |d| &mut d.project,
            |_, _| {},
        );
    }

    /// Asks for the reviews again now.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.start_poll(cx);
    }

    fn start_poll(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok((previous, changes)) = weak.read_with(cx, |this, _| (this.hash, this.changes)) else {
                    return;
                };
                let client = client.clone();
                let answer = cx
                    .background_spawn(
                        async move { fetch::<ReviewsResponse>(&client, reviewer::reviews_path(), previous) },
                    )
                    .await;
                let wait = weak.update(cx, |this, cx| {
                    this.apply(answer, changes, cx);
                    if !this.wanted(cx) {
                        this.poll = None;
                        return None;
                    }
                    Some(pace(this.any_running(), this.state.read(cx).shows_reviews()))
                });
                let Ok(Some(wait)) = wait else { return };
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    fn apply(&mut self, answer: Result<Fetch<ReviewsResponse>, ApiError>, changes: u64, cx: &mut Context<Self>) {
        if self.sending > 0 || changes != self.changes {
            return;
        }
        match answer {
            Ok(Fetch::Changed(reviews, hash)) => {
                (self.reviews, self.hash, self.error) = (Some(reviews), hash, None);
                cx.notify();
            }
            Ok(Fetch::Unchanged) => {
                if self.error.take().is_some() {
                    cx.notify();
                }
            }
            Err(error) => {
                let text: SharedString = error.to_string().into();
                if self.error.as_ref() != Some(&text) {
                    self.error = Some(text);
                    cx.notify();
                }
            }
        }
    }

    // ---------------------------------------------------------------- changes

    fn send<T: Send + 'static>(
        &mut self,
        call: impl FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.send_or(call, done, |this, why, cx| this.say(why, Tone::Bad, cx), cx);
    }

    /// [`Self::send`] with what to do after an error instead of only saying it.
    fn send_or<T: Send + 'static>(
        &mut self,
        call: impl FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        failed: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.changes += 1;
        self.sending += 1;
        let task = self.state.read(cx).call(cx, call);
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                this.sending -= 1;
                this.starting = false;
                this.hash = 0;
                match answer {
                    Ok(answer) => done(this, answer, cx),
                    Err(error) => failed(this, error.to_string(), cx),
                }
                this.start_poll(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn say(&self, text: String, tone: Tone, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.say(text, tone, cx));
    }

    /// Shows this version of a review until the next answer.
    pub fn put(&mut self, review: AgentReview, cx: &mut Context<Self>) {
        let list = Arc::make_mut(self.reviews.get_or_insert_default());
        match list.reviews.iter_mut().find(|r| r.id == review.id) {
            Some(old) if *old == review => return,
            Some(old) => *old = review,
            None => list.reviews.insert(0, review),
        }
        self.hash = 0;
        cx.notify();
    }

    /// Starts a review and opens it. Without a `pick` the rules decide which model reviews.
    pub fn start(&mut self, project: &str, target: Value, pick: Option<Use>, note: String, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        self.starting = true;
        let mut body = json!({ "project_id": project, "target": target, "use": pick });
        if !note.is_empty() {
            body["note"] = note.clone().into();
        }
        self.send_or(
            move |c| post::<AgentReview>(c, reviewer::reviews_path(), &body),
            |this, review, cx| {
                let id: SharedString = review.id.clone().into();
                this.put(review, cx);
                this.state.update(cx, |s, cx| s.go(|place| place.review = Some(id), cx));
            },
            |this, why, cx| this.unsent(None, note, why, cx),
            cx,
        );
    }

    /// Says why a text was not taken, and gives it back.
    fn unsent(&mut self, to: Option<SharedString>, text: String, why: String, cx: &mut Context<Self>) {
        cx.emit(Unsent { to, text });
        self.say(why, Tone::Bad, cx);
    }

    /// Stops the agent, changes a finding: an action that answers with the review.
    fn act(&mut self, path: String, body: Value, cx: &mut Context<Self>) {
        self.send(
            move |c| post::<AgentReview>(c, &path, &body),
            |this, review, cx| this.put(review, cx),
            cx,
        );
    }

    pub fn message(&mut self, id: &str, text: String, cx: &mut Context<Self>) {
        let path = reviewer::review_action_path(id, "message");
        let (to, body) = (Some(id.to_string().into()), json!({ "text": text }));
        self.send_or(
            move |c| post::<AgentReview>(c, &path, &body),
            |this, review, cx| this.put(review, cx),
            |this, why, cx| this.unsent(to, text, why, cx),
            cx,
        );
    }

    pub fn stop(&mut self, id: &str, cx: &mut Context<Self>) {
        self.act(reviewer::review_action_path(id, "stop"), json!({}), cx);
    }

    /// Accepts, dismisses or reopens a finding. The reason of a dismissal is remembered.
    pub fn set_finding(
        &mut self,
        id: &str,
        finding: &str,
        state: &'static str,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(list) = &mut self.reviews
            && let Some(review) = Arc::make_mut(list).reviews.iter_mut().find(|r| r.id == id)
            && let Some(finding) = review.findings.iter_mut().find(|f| f.id == finding)
        {
            finding.state = state.into();
            finding.reason = reason.clone();
        }
        let path = reviewer::finding_path(id, finding);
        self.act(path, json!({ "state": state, "reason": reason }), cx);
    }

    /// Deletes a review and its chat.
    pub fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(list) = &mut self.reviews {
            Arc::make_mut(list).reviews.retain(|r| r.id != id);
        }
        let path = reviewer::review_path(id);
        self.send(move |c| delete(c, &path), |_, _, _| {}, cx);
    }

    /// Posts the review to its pull request.
    pub fn post_to_github(&mut self, id: &str, event: &'static str, cx: &mut Context<Self>) {
        let path = reviewer::review_action_path(id, "github");
        let id = id.to_string();
        self.send(
            move |c| post::<reviewer::Posted>(c, &path, &json!({ "event": event })),
            move |this, posted, cx| {
                if let Some(mut review) = this.review(&id).cloned() {
                    review.posted_url = Some(posted.url);
                    this.put(review, cx);
                }
                this.say("The review is on GitHub.".into(), Tone::Ok, cx);
            },
            cx,
        );
    }

    /// Changes how many tokens a review may use.
    pub fn save_limit(&mut self, max_tokens: i64, cx: &mut Context<Self>) {
        let patch = json!({ "max_tokens": max_tokens });
        self.send_or(
            move |c| post::<ReviewerStatus>(c, reviewer::reviewer_path(), &patch),
            |this, _, cx| {
                cx.emit(LimitSaved(Ok(())));
                this.load_status(cx);
            },
            |_, why, cx| cx.emit(LimitSaved(Err(why.into()))),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reviews_are_asked_for_seldom_while_only_the_sidebar_counts_them() {
        assert_eq!(pace(false, true), EVERY);
        assert_eq!(
            pace(true, false),
            EVERY,
            "a review that runs is followed wherever the user is"
        );
        assert_eq!(pace(true, true), EVERY);
        assert_eq!(pace(false, false), EVERY_COUNT);
        assert!(EVERY < EVERY_COUNT);
    }
}
