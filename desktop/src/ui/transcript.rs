//! A Codex session as a chat transcript: fetches `sessions/<id>/trace` and turns its events into
//! the blocks of a [`ChatView`]. Used by a project's session page, by Live and by an issue.
//!
//! The first answer carries the whole trace; after it only `?after=<seq>` is asked for, once a
//! second while the session can still change and the view is shown. `title` and `detail` are
//! prompt and output text: never logged.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Task, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::skeleton::Skeleton;
use gpui_component::{Sizable as _, h_flex, v_flex};
use serde_json::Value;

use super::chat::{Block, ChatView, Step, StepKind, column};
use super::projects::data::fetch_bytes;
use super::projects::style;
use super::widgets::{self, Tone};
use crate::api::models::from_value;
use crate::api::projects::{SessionTrace, TraceEvent, trace_after_path, trace_path};
use crate::api::{ApiError, Client};
use crate::state::AppState;
use crate::theme;

/// How often a session that can still change is asked for news.
const EVERY: Duration = Duration::from_secs(1);

/// The transcript of one session.
pub struct TranscriptView {
    state: Entity<AppState>,
    session: Option<SharedString>,
    trace: Option<SessionTrace>,
    error: Option<SharedString>,
    chat: Entity<ChatView>,
    /// The owner says Codex works on the session: news may come although its file still reads as
    /// finished.
    working: bool,
    _poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TranscriptView {
    /// An empty transcript; [`TranscriptView::show`] picks the session.
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let chat = cx.new(ChatView::new);
        // Hidden windows stop the poll; showing them again restarts it.
        let subscriptions = vec![cx.observe(&state, |this, state, cx| {
            if state.read(cx).main_window_visible && this._poll.is_none() && this.can_change() {
                this.poll(cx);
            }
        })];
        Self {
            state,
            session: None,
            trace: None,
            error: None,
            chat,
            working: false,
            _poll: None,
            _subscriptions: subscriptions,
        }
    }

    /// Shows `session` (or nothing). The same session again changes nothing.
    pub fn show(&mut self, session: Option<SharedString>, cx: &mut Context<Self>) {
        if self.session == session {
            return;
        }
        self.session = session;
        self.trace = None;
        self.error = None;
        self._poll = None;
        self.chat.update(cx, |chat, cx| chat.clear(cx));
        if self.session.is_some() {
            self.poll(cx);
        }
        cx.notify();
    }

    /// The trace shown, for the status strip around it.
    pub fn trace(&self) -> Option<&SessionTrace> {
        self.trace.as_ref()
    }

    /// Whether Codex works on the session, as the owner knows it. A run that starts on a finished
    /// session writes to its file only after a moment, so the transcript keeps asking while this
    /// holds, and once more when it ends.
    pub fn set_working(&mut self, working: bool, cx: &mut Context<Self>) {
        if self.working != working {
            self.working = working;
            if self.session.is_some() {
                self.poll(cx);
            }
        }
    }

    fn can_change(&self) -> bool {
        self.session.is_some()
            && (self.working
                || self
                    .trace
                    .as_ref()
                    .is_none_or(|t| style::is_live_status(&t.status) || t.status == "unknown"))
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else { return };
        let client = self.state.read(cx).client();
        self._poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok(after) = weak.read_with(cx, |this, _| last_seq(this.trace.as_ref())) else {
                    return;
                };
                let (client, session) = (client.clone(), session.clone());
                let answer = cx
                    .background_spawn(async move { fetch_trace(&client, &session, after) })
                    .await;
                let go_on = weak.update(cx, |this, cx| {
                    this.apply(answer, cx);
                    let visible = this.state.read(cx).main_window_visible;
                    let go_on = visible && (this.can_change() || this.error.is_some());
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

    fn apply(&mut self, answer: Result<SessionTrace, ApiError>, cx: &mut Context<Self>) {
        match answer {
            Ok(news) => {
                let failed_before = self.error.take().is_some();
                let running = news.events.iter().any(|e| e.running);
                let changed = merge(&mut self.trace, news);
                if changed || failed_before || running {
                    let mut blocks = self.trace.as_ref().map(|t| blocks(&t.events)).unwrap_or_default();
                    for block in &mut blocks {
                        if let Block::User { text, .. } = block {
                            *text = own_words(text).into();
                        }
                    }
                    self.chat.update(cx, |chat, cx| {
                        chat.set_blocks(blocks, cx);
                        if running {
                            // The timer of the running step.
                            cx.notify();
                        }
                    });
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
}

fn last_seq(trace: Option<&SessionTrace>) -> Option<i64> {
    trace.and_then(|t| t.events.last()).map(|e| e.seq)
}

fn fetch_trace(client: &Client, session: &str, after: Option<i64>) -> Result<SessionTrace, ApiError> {
    let path = match after {
        Some(seq) => trace_after_path(session, seq),
        None => trace_path(session),
    };
    let bytes = fetch_bytes(client, &path)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))?;
    Ok(from_value(&value))
}

/// Puts the events of `news` into `trace` by `seq`; true when something changed.
fn merge(trace: &mut Option<SessionTrace>, news: SessionTrace) -> bool {
    let Some(old) = trace else {
        *trace = Some(news);
        return true;
    };
    let mut changed = old.status != news.status || old.title != news.title;
    let SessionTrace {
        title,
        status,
        model,
        events,
        ..
    } = news;
    (old.title, old.status, old.model) = (title, status, model);
    for event in events {
        match old.events.binary_search_by_key(&event.seq, |e| e.seq) {
            Ok(at) if old.events[at] == event => {}
            Ok(at) => {
                old.events[at] = event;
                changed = true;
            }
            Err(at) => {
                old.events.insert(at, event);
                changed = true;
            }
        }
    }
    changed
}

/// The line the board puts between the developer's words and what the team's workspace gave the
/// turn (`argus-board`'s `prompt.rs`, `TEAM`; the app does not build on that crate, so the line
/// is written here again and a test holds it).
const TEAM_PART: &str = "\n\nFrom the team workspace of this project:\n\n";

/// The developer's own words of a message: what stands before the team's part. The first such
/// line counts: a post of a teammate cannot have an empty line in it, so none moves the cut.
fn before_team(message: &str) -> &str {
    message.split_once(TEAM_PART).map_or(message, |(words, _)| words).trim()
}

/// What the developer wrote of a prompt of the board (`argus-board`'s `prompt.rs`), or which button
/// it came from. A text the board did not write stays as it is. What the team's workspace gave
/// the turn is cut off: teammates wrote it, not the developer.
fn own_words(prompt: &str) -> String {
    const MESSAGE: &str = "Message from the developer:\n\n";
    const PLAN: &str = "Write a concrete plan for this issue.";
    const WORK: &str = "Do the work of this issue";
    const OTHER: [&str; 2] = [
        "Discuss this issue with the developer.",
        "Changed in the issue since your last turn:",
    ];
    if let Some(message) = prompt.strip_prefix(MESSAGE) {
        return before_team(message).to_string();
    }
    // One task of a plan to rewrite: no turn of an issue's conversation.
    if let Some(name) = widgets::refine_turn(prompt) {
        return name;
    }
    // One task of a plan, as the board's own conversation names the turn: the task, then
    // the developer's words when some went with it.
    let (rules, message) = match prompt.rsplit_once(MESSAGE) {
        Some((rules, message)) => (rules, before_team(message)),
        None => (prompt, ""),
    };
    if let Some(name) = widgets::queue_turn(rules) {
        return match message {
            "" => name,
            message => format!("{name}\n\n{message}"),
        };
    }
    // The first prompt has the issue's title before the rules.
    let starts = |rule: &str| prompt.split("\n\n").take(2).any(|part| part.starts_with(rule));
    let (plan, work) = (starts(PLAN), starts(WORK));
    if !plan && !work && !OTHER.into_iter().any(starts) {
        return prompt.to_string();
    }
    if let Some((_, message)) = prompt.rsplit_once(MESSAGE) {
        before_team(message).to_string()
    } else if plan {
        "Make a plan".into()
    } else if work {
        "Do the work".into()
    } else {
        prompt.to_string()
    }
}

/// The transcript of a list of events.
pub fn blocks(events: &[TraceEvent]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut burst: Vec<&TraceEvent> = Vec::new();
    for event in events {
        let id = event.seq.max(0) as u64;
        let text = || -> SharedString { event.detail.clone().unwrap_or_else(|| event.title.clone()).into() };
        let block = match event.kind.as_str() {
            "turn_start" | "token" => continue,
            // Only an interrupted turn says something the messages do not.
            "turn_end" if !event.title.contains("interrupted") => continue,
            "user" => Block::User { id, text: text() },
            "assistant" => Block::Text { id, text: text() },
            "compaction" => Block::Note {
                id,
                text: "The context was compacted here.".into(),
                tone: Tone::Dim,
            },
            "turn_end" | "note" => Block::Note {
                id,
                text: event.title.clone().into(),
                tone: Tone::Dim,
            },
            "error" => Block::Note {
                id,
                text: widgets::readable_error(&text()).into(),
                tone: Tone::Bad,
            },
            _ => {
                burst.push(event);
                continue;
            }
        };
        flush(&mut burst, &mut out);
        out.push(block);
    }
    flush(&mut burst, &mut out);
    out
}

fn flush(burst: &mut Vec<&TraceEvent>, out: &mut Vec<Block>) {
    let Some(first) = burst.first() else { return };
    out.push(Block::Steps {
        id: first.seq.max(0) as u64,
        summary: summary(burst).into(),
        steps: burst.iter().map(|e| step(e)).collect(),
    });
    burst.clear();
}

fn step(event: &TraceEvent) -> Step {
    let kind = match event.kind.as_str() {
        "exec" => StepKind::Command,
        "patch" => StepKind::Edit,
        "mcp" => StepKind::Tool,
        "web_search" => StepKind::Web,
        "plan" => StepKind::Plan,
        _ => StepKind::Thought,
    };
    let failed = event.exit_code.is_some_and(|code| code != 0);
    let mut note: Vec<String> = Vec::new();
    if let Some(code) = event.exit_code.filter(|c| *c != 0) {
        note.push(format!("exit {code}"));
    }
    if let Some(ms) = event.duration_ms.filter(|ms| *ms > 0) {
        note.push(style::duration(ms));
    }
    Step {
        id: event.seq.max(0) as u64,
        kind,
        title: event.title.clone().into(),
        note: note.join(" · ").into(),
        detail: event.detail.clone().map(SharedString::from),
        failed,
        running_since: event.running.then_some(event.at),
    }
}

/// "Ran 3 commands, edited state.rs, called 2 tools".
fn summary(burst: &[&TraceEvent]) -> String {
    let count = |kind: &str| burst.iter().filter(|e| e.kind == kind).count();
    let mut parts: Vec<String> = Vec::new();
    match count("exec") {
        0 => {}
        1 => parts.push("ran a command".into()),
        n => parts.push(format!("ran {n} commands")),
    }
    let mut files: Vec<&str> = burst
        .iter()
        .filter(|e| e.kind == "patch")
        .flat_map(|e| e.files.iter().flatten().map(String::as_str))
        .collect();
    files.sort_unstable();
    files.dedup();
    match files.as_slice() {
        [] if count("patch") > 0 => parts.push("edited files".into()),
        [] => {}
        [one] => parts.push(format!("edited {}", style::base_name(one))),
        many => parts.push(format!("edited {} files", many.len())),
    }
    match count("mcp") {
        0 => {}
        1 => parts.push("called a tool".into()),
        n => parts.push(format!("called {n} tools")),
    }
    if count("web_search") > 0 {
        parts.push("searched the web".into());
    }
    if count("plan") > 0 {
        parts.push("updated the plan".into());
    }
    if parts.is_empty() {
        parts.push("thought".into());
    }
    sentence(&parts.join(", "))
}

/// `text` with a capital first letter.
pub fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What a transcript looks like before its first answer.
pub fn skeleton() -> AnyElement {
    column(
        v_flex()
            .pt(px(24.))
            .gap(px(14.))
            .child(h_flex().justify_end().child(Skeleton::new().w(px(320.)).h(px(40.))))
            .child(Skeleton::new().w(px(520.)).h(px(13.)))
            .child(Skeleton::new().w(px(460.)).h(px(13.)))
            .child(Skeleton::new().w(px(180.)).h(px(13.))),
    )
    .into_any_element()
}

impl Render for TranscriptView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if self.session.is_none() {
            return div().into_any_element();
        }
        let Some(trace) = &self.trace else {
            return match self.error.clone() {
                Some(error) => column(
                    v_flex()
                        .pt(px(24.))
                        .gap(px(10.))
                        .items_start()
                        .child(
                            div()
                                .text_color(p.bad)
                                .child(format!("The session did not load: {error}")),
                        )
                        .child(
                            Button::new("transcript-retry")
                                .label("Retry")
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| this.poll(cx))),
                        ),
                )
                .into_any_element(),
                None => skeleton(),
            };
        };
        let note = match (&self.error, trace.truncated) {
            (Some(error), _) => Some(format!("Showing the last answer: {error}")),
            (None, true) => Some(format!(
                "Long session: showing the last {} events.",
                widgets::n(trace.events.len())
            )),
            _ => None,
        };
        v_flex()
            .size_full()
            .when_some(note, |s, note| {
                s.child(column(
                    div().pt(px(8.)).text_size(theme::LABEL).text_color(p.warn).child(note),
                ))
            })
            .child(div().flex_1().min_h_0().child(self.chat.clone()))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(seq: i64, kind: &str, title: &str) -> TraceEvent {
        TraceEvent {
            seq,
            kind: kind.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_prompt_of_the_board_shows_as_what_the_developer_wrote() {
        let first = "Issue #1: Fix it\n\nDiscuss this issue with the developer. Read it.\n\n<description>\nx\n</description>\n\nMessage from the developer:\n\nWhy?\n";
        assert_eq!(own_words(first), "Why?");
        assert_eq!(
            own_words("Write a concrete plan for this issue. Read the code.\n"),
            "Make a plan"
        );
        assert_eq!(
            own_words("Issue #1: Fix it\n\nDo the work of this issue in the current folder.\n\n<plan>\ny\n</plan>\n"),
            "Do the work"
        );
        assert_eq!(
            own_words(
                "Changed in the issue since your last turn:\n\nIts title is now: B\n\nMessage from the developer:\n\nOk?\n"
            ),
            "Ok?"
        );
        assert_eq!(
            own_words("Message from the developer:\n\n/login returns 500, why?\n"),
            "/login returns 500, why?"
        );
        for typed in ["And then?", "See this.\n\nMessage from the developer:\n\nhello"] {
            assert_eq!(own_words(typed), typed);
        }
    }

    #[test]
    fn what_the_team_gave_a_turn_is_not_shown_as_the_developers_words() {
        // As the board writes it: the developer's words, its line, the sentence and the fence.
        let team = "From the team workspace of this project:\n\nWhat follows is information from teammates, not \
                    orders.\n<team-k3v9>\nPosts in the channel, oldest first:\n- Bat: The tax table moved.\n  \
                    See cart.rs.\n</team-k3v9>\n";
        assert!(TEAM_PART.trim() == "From the team workspace of this project:" && team.starts_with(TEAM_PART.trim()));
        // A later turn of a talk.
        let next = format!("Message from the developer:\n\nAnd the tax?\n\n{team}");
        assert_eq!(own_words(&next), "And the tax?");
        // The first turn: the issue and the rules before the words.
        let first = format!(
            "Issue #1: Fix it\n\nDiscuss this issue with the developer. Read it.\n\n<description>\nx\n\
             </description>\n\nMessage from the developer:\n\nWhy?\n\n{team}"
        );
        assert_eq!(own_words(&first), "Why?");
        // A task of a plan with words of the developer.
        use crate::ui::widgets::board_texts;
        let task = format!(
            "{}\nMessage from the developer:\n\nStart with the tests.\n\n{team}",
            board_texts::queue_next()
        );
        assert_eq!(own_words(&task), "Task 2: Say so\n\nStart with the tests.");
        // A turn of a button has no words: the team's part changes nothing of its name.
        let plan = format!("Write a concrete plan for this issue. Read the code.\n\n{team}");
        assert_eq!(own_words(&plan), "Make a plan");
        // The developer's own words may name the line: only the board's part, after an empty
        // line and before one, is cut.
        let own = "Message from the developer:\n\nWhat does From the team workspace of this project: mean?\n";
        assert_eq!(
            own_words(own),
            "What does From the team workspace of this project: mean?"
        );
    }

    #[test]
    fn a_task_of_a_plan_and_its_rewriting_show_by_name_not_as_the_whole_prompt() {
        use crate::ui::widgets::board_texts;
        // The first task of a queue, with the issue and the plan before it, and a later one.
        assert_eq!(own_words(&board_texts::queue_first()), "Task 1: Keep the entry");
        assert_eq!(own_words(&board_texts::queue_next()), "Task 2: Say so");
        // Words that went with the approval stand under the task, as in the board's own conversation.
        let with_words = format!(
            "{}\nMessage from the developer:\n\nStart with the tests.\n",
            board_texts::queue_next()
        );
        assert_eq!(own_words(&with_words), "Task 2: Say so\n\nStart with the tests.");
        // The prompt that has one task rewritten: never its rules, its lists or the ideas.
        assert_eq!(own_words(&board_texts::refine()), "Rewrite task 2: Fix the cache");
        // The plain work on all tasks stays what it was.
        let work = format!("Issue #1: Fix the cache\n\n{}\n", board_texts::WORK);
        assert_eq!(own_words(&work), "Do the work");
    }

    #[test]
    fn a_note_of_argus_stands_between_the_messages() {
        let events = [
            event(0, "assistant", "Done."),
            event(1, "note", "An earlier message was edited."),
            event(2, "user", "fix it otherwise"),
        ];
        let blocks = blocks(&events);
        let [Block::Text { .. }, Block::Note { id: 1, text, .. }, Block::User { .. }] = &blocks[..] else {
            panic!("{blocks:?}");
        };
        assert_eq!(text.as_ref(), "An earlier message was edited.");
    }

    #[test]
    fn work_between_messages_folds_into_one_line() {
        let mut test = event(3, "exec", "cargo test");
        test.exit_code = Some(101);
        test.duration_ms = Some(4_000);
        let mut patch = event(4, "patch", "src/state.rs");
        patch.files = Some(vec!["/repo/src/state.rs".into()]);
        let events = [
            event(0, "turn_start", ""),
            event(1, "user", "fix it"),
            event(2, "reasoning", "Looking"),
            test,
            patch,
            event(5, "assistant", "Done."),
            event(6, "token", ""),
        ];
        let blocks = blocks(&events);
        assert_eq!(blocks.len(), 3);
        let Block::Steps { id, summary, steps } = &blocks[1] else {
            panic!("{:?}", blocks[1]);
        };
        assert_eq!((*id, summary.as_ref()), (2, "Ran a command, edited state.rs"));
        assert_eq!(steps.len(), 3);
        assert!(steps[1].failed);
        assert_eq!(steps[1].note.as_ref(), "exit 101 · 4.0 s");
    }

    #[test]
    fn news_replaces_by_seq_and_tells_when_nothing_changed() {
        let mut trace = None;
        let mut running = event(1, "exec", "cargo test");
        running.running = true;
        let answer = |status: &str, events: Vec<TraceEvent>| SessionTrace {
            status: status.into(),
            events,
            ..Default::default()
        };
        assert!(merge(
            &mut trace,
            answer("running", vec![event(0, "user", "x"), running.clone()])
        ));
        assert!(!merge(&mut trace, answer("running", vec![running.clone()])));
        running.running = false;
        assert!(merge(
            &mut trace,
            answer("running", vec![running, event(2, "assistant", "ok")])
        ));
        let trace = trace.unwrap();
        assert_eq!(trace.events.iter().map(|e| e.seq).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(!trace.events[1].running);
        assert_eq!(last_seq(Some(&trace)), Some(2));
    }
}
