//! The conversation of an issue: one for every model that answers in it, kept by Argus.
//!
//! The items come from `GET board/issues/<id>/items?after=`, asked for again while a model works.
//! An issue from before that has only Codex's own thread: its trace is shown until something new
//! is said.

use std::time::Duration;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, Window,
    div, px,
};
use gpui_component::h_flex;

use super::BoardData;
use crate::api::ApiError;
use crate::api::board::{Issue, IssueDetail, items_path};
use crate::api::providers::provider_name;
use crate::api::reviewer::ReviewItem;
use crate::state::AppState;
use crate::theme;
use crate::ui::chat::{Block, ChatView};
use crate::ui::projects::data::get;
use crate::ui::transcript::TranscriptView;
use crate::ui::{icons, items, parts};

/// How often a running issue is asked for news.
const EVERY: Duration = Duration::from_millis(800);

/// What stands in place of a conversation that has not begun.
fn opening(issue: &Issue) -> String {
    let running = issue.is_running();
    let work = issue.run.mode.as_deref().filter(|_| running).unwrap_or("discuss");
    let who = match &issue.run.pick {
        Some(pick) if running => provider_name(&pick.provider),
        _ => &issue.routes.of(work).provider,
    };
    match (running, who) {
        (true, "") => "Reading the issue".into(),
        (true, who) => format!("{who} is reading the issue"),
        (false, "") => "Talk this issue through".into(),
        (false, who) => format!("Talk this issue through with {who}"),
    }
}

/// The conversation, and what the user has just said while the daemon still prepares the run and
/// has not written it down.
fn shown(items: &[ReviewItem], said: Option<&SharedString>, since: i64) -> Vec<Block> {
    let mut blocks = items::blocks(items, |_| None);
    let noted = |said: &SharedString| {
        let last = items.iter().rfind(|i| i.kind == "user");
        last.is_some_and(|i| i.at >= since && i.text.trim() == said.as_ref())
    };
    if let Some(text) = said.filter(|said| !noted(said)) {
        // The number the daemon gives it next.
        let id = items.last().map_or(1, |i| i.seq.max(0) as u64 + 1);
        blocks.push(Block::User { id, text: text.clone() });
    }
    blocks
}

/// What the user has just said, as the board's data has it while the run is prepared; after that it
/// is `kept` as long as the model works: the conversation is asked for again a moment later.
fn still_said(kept: Option<SharedString>, said: Option<&SharedString>, running: bool) -> Option<SharedString> {
    said.cloned().or(kept.filter(|_| running))
}

/// The conversation of the open issue.
pub struct TalkView {
    state: Entity<AppState>,
    data: Entity<BoardData>,
    id: Option<SharedString>,
    items: Vec<ReviewItem>,
    /// What the user said last, until the model's work on it ends.
    said: Option<SharedString>,
    /// The chat has nothing to show.
    empty: bool,
    /// All items there were when it was last asked are here.
    loaded: bool,
    error: Option<SharedString>,
    chat: Entity<ChatView>,
    /// Codex's own thread.
    transcript: Entity<TranscriptView>,
    poll: Option<Task<()>>,
}

impl TalkView {
    pub fn new(state: Entity<AppState>, data: Entity<BoardData>, cx: &mut Context<Self>) -> Self {
        let chat = cx.new(ChatView::new);
        let transcript = cx.new(|cx| TranscriptView::new(state.clone(), cx));
        Self {
            state,
            data,
            id: None,
            items: Vec::new(),
            said: None,
            empty: true,
            loaded: false,
            error: None,
            chat,
            transcript,
            poll: None,
        }
    }

    /// Follows the open issue; `None` while the board is not shown. Called on all news of it.
    pub fn show(&mut self, id: Option<SharedString>, cx: &mut Context<Self>) {
        let id = id.filter(|_| self.state.read(cx).main_window_visible);
        if id.is_none() {
            // What is said meanwhile is asked for when it is shown again.
            self.poll = None;
            self.loaded = false;
        } else if id != self.id {
            self.id = id.clone();
            self.items.clear();
            self.said = None;
            self.loaded = false;
            self.error = None;
            self.poll = None;
            self.chat.update(cx, |chat, cx| chat.clear(cx));
        }
        let issue = id.and_then(|id| self.data.read(cx).issue(&id).cloned());
        let running = issue.as_ref().is_some_and(Issue::is_running);
        if issue.is_some() && self.poll.is_none() && (!self.loaded || running) {
            self.ask(cx);
        }
        self.lay_out(cx);
        let thread = issue.and_then(|i| i.session_id).filter(|_| self.only_thread());
        self.transcript.update(cx, |t, cx| {
            t.show(thread.map(SharedString::from), cx);
            t.set_working(running, cx);
        });
        cx.notify();
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let Some(id) = &self.id else { return };
        let data = self.data.read(cx);
        let issue = data.issue(id);
        let since = issue.map_or(0, |issue| issue.run.started_at);
        let running = issue.is_some_and(Issue::is_running);
        self.said = still_said(self.said.take(), data.said(id), running);
        let blocks = shown(&self.items, self.said.as_ref(), since);
        self.empty = blocks.is_empty();
        self.chat.update(cx, |chat, cx| chat.set_blocks(blocks, cx));
    }

    /// There is nothing but, at most, Codex's own thread.
    fn only_thread(&self) -> bool {
        self.loaded && self.items.is_empty()
    }

    /// The conversation says itself why the last run failed.
    pub fn ends_with_error(&self) -> bool {
        self.items.last().is_some_and(|i| i.kind == "error")
    }

    /// Keeps the end in view after the user said something.
    pub fn follow_end(&self, cx: &mut Context<Self>) {
        self.chat.update(cx, |chat, cx| chat.follow(cx));
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok((after, changes)) = weak.read_with(cx, |this, cx| {
                    (this.items.last().map(|i| i.seq), this.data.read(cx).changes())
                }) else {
                    return;
                };
                let (client, path) = (client.clone(), items_path(&id, after));
                let answer = cx
                    .background_spawn(async move { get::<IssueDetail>(&client, &path) })
                    .await;
                let go_on = weak.update(cx, |this, cx| {
                    let go_on = this.apply(answer, changes, cx);
                    if !go_on {
                        this.poll = None;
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
    fn apply(&mut self, answer: Result<IssueDetail, ApiError>, changes: u64, cx: &mut Context<Self>) -> bool {
        let go_on = match answer {
            Ok(IssueDetail { issue, items: news }) => {
                (self.loaded, self.error) = (true, None);
                if !issue.is_running() {
                    items::end(&mut self.items);
                }
                items::merge(&mut self.items, news);
                if self.items.iter().any(|i| i.running) {
                    // The time of the running step moves on.
                    self.chat.update(cx, |_, cx| cx.notify());
                }
                let running = issue.is_running();
                self.data.update(cx, |data, cx| data.news(issue, changes, cx));
                // A run that was just started shows on the board first.
                let shown = self.id.as_ref().and_then(|id| self.data.read(cx).issue(id));
                running || shown.is_some_and(Issue::is_running)
            }
            // An older daemon keeps no conversation.
            Err(error) if error.is_missing_endpoint() => {
                self.loaded = true;
                false
            }
            Err(error) => {
                self.error = Some(error.to_string().into());
                true
            }
        };
        self.show(self.id.clone(), cx);
        go_on
    }
}

impl Render for TalkView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(issue) = self.id.as_ref().and_then(|id| self.data.read(cx).issue(id)) else {
            return div().into_any_element();
        };
        if !self.empty {
            return self.chat.clone().into_any_element();
        }
        let (title, text) = match (&self.error, self.loaded) {
            (Some(error), false) => ("The conversation did not load".to_string(), error.clone()),
            (None, false) => return div().into_any_element(),
            _ if issue.session_id.is_some() => return self.transcript.clone().into_any_element(),
            _ => (
                opening(issue),
                "Ask questions first, let it make a plan, then start the work. It stays one conversation, whichever \
                 model answers."
                    .into(),
            ),
        };
        h_flex()
            .size_full()
            .justify_center()
            .child(div().w_full().max_w(px(360.)).px(theme::LG).child(parts::placeholder(
                icons::messages(),
                title,
                text,
                None,
                &p,
            )))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::providers::Use;

    #[test]
    fn what_was_said_shows_until_the_conversation_has_it() {
        let said = |text: &str, seq, at| ReviewItem {
            kind: "user".into(),
            text: text.into(),
            seq,
            at,
            ..Default::default()
        };
        let texts = |items: &[ReviewItem], new: Option<&str>| -> Vec<(u64, String)> {
            let new = new.map(|text| SharedString::from(text.to_string()));
            let blocks = shown(items, new.as_ref(), 100).into_iter();
            let user = |block| match block {
                Block::User { id, text } => (id, text.to_string()),
                _ => unreachable!("only the user speaks here"),
            };
            blocks.map(user).collect()
        };
        assert_eq!(texts(&[], None), []);
        assert_eq!(texts(&[], Some("Why?")), [(1, "Why?".to_string())]);
        let before = [said("Why?", 4, 90)];
        let both = [(4, "Why?".to_string()), (5, "Why?".to_string())];
        assert_eq!(texts(&before, Some("Why?")), both, "asked once more");
        let noted = [said("Why?", 4, 90), said("Why?\n", 5, 101)];
        assert_eq!(texts(&noted, Some("Why?")).len(), 2, "the daemon has it now");
        assert_eq!(texts(&before, None).len(), 1);

        let why = || Some(SharedString::from("Why?"));
        assert_eq!(still_said(None, why().as_ref(), true), why());
        assert_eq!(
            still_said(why(), None, true),
            why(),
            "started, and not asked for again yet"
        );
        assert_eq!(still_said(why(), None, false), None, "it did not start, or it ended");
        assert_eq!(still_said(why(), Some(&"And?".into()), true), Some("And?".into()));
    }

    #[test]
    fn the_one_who_answers_is_named() {
        let mut issue = Issue::default();
        assert_eq!(opening(&issue), "Talk this issue through");
        issue.routes.discuss.provider = "Claude".into();
        assert_eq!(opening(&issue), "Talk this issue through with Claude");
        issue.routes.plan.provider = "Codex".into();
        issue.run.mode = Some("plan".into());
        assert_eq!(opening(&issue), "Talk this issue through with Claude");
        issue.run.state = "running".into();
        assert_eq!(
            opening(&issue),
            "Codex is reading the issue",
            "its plans go to another one"
        );
        issue.routes.plan.provider.clear();
        issue.run.pick = Some(Use {
            provider: "codex".into(),
            ..Default::default()
        });
        assert_eq!(opening(&issue), "Codex is reading the issue");
    }
}
