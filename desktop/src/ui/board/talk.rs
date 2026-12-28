//! The conversation of an issue: one for every model that answers in it, kept by Argus.
//!
//! The items come from `GET board/issues/<id>/items?after=`, asked for again while a model works.
//! The same answer carries what a model proposes for one task of the plan, or still writes
//! (`refine`): it is passed on to the board's data, and asked for again until it is written.
//! An issue from before that has only Codex's own thread: its trace is shown until something new
//! is said.
//!
//! Before the plan of an issue is approved its page shows no conversation; this view then only
//! asks (for the proposal of a refine). After that it is the page.
//!
//! **A task of the queue is a marker, not a message.** The engine writes down each task it sends
//! as what the user said: `Task 2: <title>`. No one typed that, so it is drawn as a quiet line
//! with the number and the title of the task ([`task_mark`]), and what follows is the model's
//! work on it. Words of the user's own that came with it stand under it as a message. A row is
//! taken for a marker by its words and by the run that answers it ([`rows_of_work`]), never by
//! its words alone: what the user typed and sent as a question stays a message, whatever it says.
//! And only in an issue that has a list to send from ([`has_list`]): without tasks and without
//! a queue no task was ever sent, and what begins like one is what the user typed.

use std::time::Duration;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task, div, px,
};
use gpui_component::h_flex;

use super::BoardData;
use crate::api::ApiError;
use crate::api::board::{Issue, IssueDetail, items_path};
use crate::api::providers::provider_name;
use crate::api::reviewer::ReviewItem;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::{Block, ChatView};
use crate::ui::projects::data::get;
use crate::ui::transcript::TranscriptView;
use crate::ui::{icons, items, parts, widgets};

/// How often a running issue is asked for news.
const EVERY: Duration = Duration::from_millis(800);

/// What is said in a conversation that has not begun.
const HOW: &str =
    "Ask questions first, let it make a plan, then start the work. It stays one conversation, whichever model answers.";

/// What is said in the empty conversation of an issue that is done or canceled: nothing invites
/// to a first step there.
const HOW_FINISHED: &str = "Nothing was said in its conversation. You can still ask about it.";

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
        // A finished issue is not talked through first: it says what it is.
        (false, _) if issue.status == "done" => "This issue is done".into(),
        (false, _) if issue.status == "canceled" => "This issue is canceled".into(),
        (false, "") => "Talk this issue through".into(),
        (false, who) => format!("Talk this issue through with {who}"),
    }
}

/// The line under [`opening`]: how a conversation goes, or what is true of a finished issue.
fn how(issue: &Issue) -> &'static str {
    if issue.is_open() || issue.is_running() {
        HOW
    } else {
        HOW_FINISHED
    }
}

/// A task of the queue as the engine wrote it down in the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TaskMark {
    /// The number of the task, from 1.
    pub number: usize,
    pub title: SharedString,
    /// Words that came with it, under its first line: the user's own.
    pub words: SharedString,
}

/// Reads what the user "said" as the task a queue sent. Two things must hold, and a message the
/// user typed and sent as a question cannot have the second one:
///
/// - **Its words are what the engine writes** for a task of a queue: the first line is
///   `Task <n>: <title>`, with a number from 1 on and a title; after it nothing, or an empty
///   line and then the words of the user that went with the approval.
/// - **`work`: the run that answers it is a run of work** ([`rows_of_work`]). A queue sends
///   its tasks as work. What is sent with "Ask" or the Enter key is answered by a run that only
///   reads, and "Make plan" by a plan run: neither is a marker, whatever its words.
///
/// Neither the number nor the title is compared with the plan as it is now. A task that got
/// another title later stays a marker, and so do the tasks of an older plan after a new one was
/// written (which has no queue until it is approved).
///
/// The limit: in an issue with tasks or a queue ([`has_list`]), a message of the user's own
/// whose first line is exactly such a line, sent with "Continue work", is answered by a run of
/// work too and is drawn as a marker. Only a field of the engine on the row could tell that one
/// apart.
pub(super) fn task_mark(text: &str, work: bool) -> Option<TaskMark> {
    if !work {
        return None;
    }
    let text = text.trim();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let (number, title) = first.strip_prefix("Task ")?.split_once(": ")?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: usize = number.parse().ok().filter(|number| *number > 0)?;
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    // Words under the first line stand after an empty line, as the engine puts them there.
    let words = match rest {
        "" => "",
        rest => rest.strip_prefix('\n').or_else(|| rest.strip_prefix("\r\n"))?,
    };
    Some(TaskMark {
        number,
        title: title.to_string().into(),
        words: words.trim().to_string().into(),
    })
}

/// When the run of an issue began, in the unit the rows of a conversation have their time in.
/// The engine gives the start of a run in seconds and the time of a row in milliseconds.
fn began(issue: &Issue) -> i64 {
    issue.run.started_at.saturating_mul(1000)
}

/// The run that goes on is a run of work.
fn works_now(issue: &Issue) -> bool {
    issue.is_running() && issue.run.mode.as_deref() == Some("work")
}

/// The issue has, or had, a list a task can be sent from: tasks, or a queue. In an issue that
/// has neither, no row is the row of a task: the user typed it and sent it as work ("Start
/// without a plan", "Continue work"), and it stays a message whatever its words. The rows of
/// an older plan stay markers while the issue has tasks. A known limit: when a model writes a
/// new plan without tasks after a queue ran, the issue has neither, and the rows of the old
/// tasks are drawn as messages. The row itself does not say who wrote it.
fn has_list(issue: &Issue) -> bool {
    issue.queue.is_some() || !issue.tasks.is_empty()
}

/// The rows of the user that a run of work answered, by their number. The engine writes the
/// row of a run (`run`, with what the run does as its text: `discuss`, `plan` or `work`)
/// directly after the row of the user it answers. A row of the user that no run follows yet
/// belongs to the run that goes on, when it was written since that run began (`since`, in
/// milliseconds).
fn rows_of_work(items: &[ReviewItem], issue: &Issue, since: i64) -> HashSet<u64> {
    let mut rows = HashSet::new();
    // The last row of the user, while no run has answered it.
    let mut asked: Option<&ReviewItem> = None;
    for item in items {
        match item.kind.as_str() {
            "user" => asked = Some(item),
            "run" => {
                if let Some(row) = asked.take().filter(|_| item.text == "work") {
                    rows.insert(row.seq.max(0) as u64);
                }
            }
            _ => {}
        }
    }
    if let Some(row) = asked.filter(|row| works_now(issue) && row.at >= since) {
        rows.insert(row.seq.max(0) as u64);
    }
    rows
}

/// What changes when a marker looks different: its number and its title.
fn mark_version(mark: &TaskMark) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (mark.number, mark.title.as_ref()).hash(&mut hasher);
    hasher.finish()
}

/// The markers of a conversation by the number of their row.
type Marks = HashMap<u64, TaskMark>;

/// The conversation, and what the user has just said while the daemon still prepares the run and
/// has not written it down. A task the queue sent is a marker row ([`Block::Custom`], kept in
/// `marks` by its number) in place of a message of the user's. `since`: when the run of the
/// issue began, in milliseconds ([`began`]).
fn shown(
    items: &[ReviewItem],
    said: Option<&SharedString>,
    since: i64,
    issue: &Issue,
    marks: &mut Marks,
) -> Vec<Block> {
    let mut blocks = items::blocks(items, |_| None);
    let mut work = rows_of_work(items, issue, since);
    if let Some(text) = said.filter(|said| !noted(items, said, since)) {
        // The number the daemon gives it next.
        let id = items.last().map_or(1, |i| i.seq.max(0) as u64 + 1);
        // It started the run that goes on.
        if works_now(issue) {
            work.insert(id);
        }
        blocks.push(Block::User { id, text: text.clone() });
    }
    marks.clear();
    let listed = has_list(issue);
    let mut rows = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mark = match &block {
            Block::User { id, text } => task_mark(text, listed && work.contains(id)),
            _ => None,
        };
        match (block, mark) {
            (Block::User { id, .. }, Some(mark)) => {
                rows.push(Block::Custom {
                    id,
                    version: mark_version(&mark),
                });
                if !mark.words.is_empty() {
                    rows.push(Block::User {
                        id,
                        text: mark.words.clone(),
                    });
                }
                marks.insert(id, mark);
            }
            (block, _) => rows.push(block),
        }
    }
    rows
}

/// The conversation has what the user said to start the run that began at `since` (in
/// milliseconds, [`began`]): one of the rows of the user since then says it. Not the last one
/// alone: a queue writes the next task down as a row of the user while the run still goes on,
/// and what started the run would then count as unsaid and be shown once more under it. And no
/// row from before: a queue that is continued sends the task it stopped in once more, in the
/// same words as the first time.
fn noted(items: &[ReviewItem], said: &SharedString, since: i64) -> bool {
    let rows = items.iter().rev().filter(|i| i.kind == "user");
    rows.take_while(|i| i.at >= since)
        .any(|i| i.text.trim() == said.as_ref())
}

/// What was kept as said is kept no longer: the conversation has it ([`noted`]), or, once the
/// engine has answered the start (`answered`), the run has written its row of the user,
/// whatever that row says. A run writes one such row when it begins. Its words are not always
/// the ones the app showed from the click on: the title of the task was changed a moment
/// before, or the engine sent another task than the app took for the next one. What was kept
/// would then never be found in the conversation and would stand at its end, as one more row,
/// for as long as the queue runs.
fn written(items: &[ReviewItem], kept: &SharedString, answered: bool, since: i64) -> bool {
    let last = || items.iter().rev().find(|i| i.kind == "user");
    noted(items, kept, since) || (answered && last().is_some_and(|i| i.at >= since))
}

/// The quiet row of a task the queue sent: its number, its title, and a thin line to the edge.
fn mark_row(id: u64, mark: &TaskMark, p: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .pt(theme::SM)
        .gap(theme::SM)
        .text_size(theme::LABEL)
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(theme::tabular())
                .text_color(p.dim)
                .child(format!("Task {}", mark.number)),
        )
        .child(
            div()
                .id(("issue-task-mark-title", id))
                .min_w_0()
                .truncate()
                .text_color(p.ink)
                .tooltip(widgets::wide_tip(mark.title.clone()))
                .child(mark.title.clone()),
        )
        .child(div().flex_1().min_w(px(24.)).h(px(1.)).bg(p.hairline))
        .into_any_element()
}

/// What the user has just said, as the board's data has it while the run is prepared; after that it
/// is `kept` as long as the model works: the conversation is asked for again a moment later.
/// `written`: the conversation has what was kept, so it is kept no longer. A queue goes on for
/// many tasks in one run; what started it must not come back when the next task is written down.
fn still_said(
    kept: Option<SharedString>,
    said: Option<&SharedString>,
    running: bool,
    written: bool,
) -> Option<SharedString> {
    said.cloned().or(kept.filter(|_| running && !written))
}

/// Whether the conversation is asked for: it is not here yet, a model works on the issue, or one
/// writes a proposal for a task of its plan (that arrives with the same answer).
fn asks(loaded: bool, running: bool, refining: bool) -> bool {
    !loaded || running || refining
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
    /// The tasks the queue sent, by the number of their row: the chat draws them through this.
    marks: Rc<RefCell<Marks>>,
    chat: Entity<ChatView>,
    /// Codex's own thread.
    transcript: Entity<TranscriptView>,
    poll: Option<Task<()>>,
}

impl TalkView {
    pub fn new(state: Entity<AppState>, data: Entity<BoardData>, cx: &mut Context<Self>) -> Self {
        let chat = cx.new(ChatView::new);
        let marks = Rc::new(RefCell::new(Marks::new()));
        let rows = marks.clone();
        chat.update(cx, |chat, _| {
            chat.set_custom(move |id, _, cx| match rows.borrow().get(&id) {
                Some(mark) => mark_row(id, mark, &theme::palette(cx)),
                None => div().into_any_element(),
            })
        });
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
            marks,
            chat,
            transcript,
            poll: None,
        }
    }

    /// Follows the open issue; `None` while the board is not shown. Called on all news of it.
    pub fn show(&mut self, id: Option<SharedString>, cx: &mut Context<Self>) {
        let id = id.filter(|_| self.state.read(cx).main_window_visible);
        let mut anew = false;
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
            self.marks.borrow_mut().clear();
            self.chat.update(cx, |chat, cx| chat.clear(cx));
            anew = true;
        }
        let refining = id.as_ref().is_some_and(|id| self.data.read(cx).refining(id));
        let issue = id.and_then(|id| self.data.read(cx).issue(&id).cloned());
        let running = issue.as_ref().is_some_and(Issue::is_running);
        if issue.is_some() && self.poll.is_none() && asks(self.loaded, running, refining) {
            self.ask(cx);
        }
        self.lay_out(cx);
        if anew {
            // A conversation is read from its end. After the rows are laid out: a row that
            // comes in over the first one would push it away.
            self.chat.update(cx, |chat, cx| chat.follow(cx));
        }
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
        let Some(issue) = data.issue(id) else { return };
        let since = began(issue);
        let pending = data.said(id);
        let kept = self.said.as_ref();
        let written = kept.is_some_and(|kept| written(&self.items, kept, pending.is_none(), since));
        self.said = still_said(self.said.take(), pending, issue.is_running(), written);
        let blocks = shown(
            &self.items,
            self.said.as_ref(),
            since,
            issue,
            &mut self.marks.borrow_mut(),
        );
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
            Ok(IssueDetail {
                issue,
                items: news,
                refine,
            }) => {
                (self.loaded, self.error) = (true, None);
                if !issue.is_running() {
                    items::end(&mut self.items);
                }
                items::merge(&mut self.items, news);
                if self.items.iter().any(|i| i.running) {
                    // The time of the running step moves on.
                    self.chat.update(cx, |_, cx| cx.notify());
                }
                let (running, of) = (issue.is_running(), issue.id.clone());
                self.data.update(cx, |data, cx| {
                    data.news(issue, changes, cx);
                    data.take_refine(&of, refine, changes, cx);
                });
                // A run that was just started shows on the board first; so does a proposal.
                let data = self.data.read(cx);
                let shown = self.id.as_ref().and_then(|id| data.issue(id));
                running || shown.is_some_and(Issue::is_running) || data.refining(&of)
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
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(issue) = self.id.as_ref().and_then(|id| self.data.read(cx).issue(id)) else {
            return div().into_any_element();
        };
        // Codex's own thread is all there is.
        let thread = self.empty && self.loaded && issue.session_id.is_some();
        if !self.empty {
            return self.chat.clone().into_any_element();
        }
        let (title, text) = match (&self.error, self.loaded) {
            (Some(error), false) => ("The conversation did not load".to_string(), error.clone()),
            (None, false) => return div().into_any_element(),
            _ if thread => return self.transcript.clone().into_any_element(),
            _ => (opening(issue), how(issue).into()),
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
    use crate::api::board::{PlanTask, Queue};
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
            let blocks = shown(items, new.as_ref(), 100, &Issue::default(), &mut Marks::new()).into_iter();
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
        assert_eq!(still_said(None, why().as_ref(), true, false), why());
        assert_eq!(
            still_said(why(), None, true, false),
            why(),
            "started, and not asked for again yet"
        );
        assert_eq!(
            still_said(why(), None, false, false),
            None,
            "it did not start, or it ended"
        );
        assert_eq!(
            still_said(why(), Some(&"And?".into()), true, false),
            Some("And?".into())
        );
        assert_eq!(
            still_said(why(), None, true, true),
            None,
            "the conversation has it: it is kept no longer"
        );
    }

    #[test]
    fn words_sent_with_an_approval_are_a_marker_and_then_a_message() {
        // The row of the user as the engine writes it when words go with the approval: the
        // task, an empty line, the words.
        let text = "Task 1: List the steps\n\nMind the tone.\nKeep it short.";
        let mut issue = planned();
        // The run of work the row started goes on.
        issue.run.state = "running".into();
        issue.run.mode = Some("work".into());
        let item = ReviewItem {
            kind: "user".into(),
            text: text.into(),
            seq: 1,
            at: 120,
            ..Default::default()
        };
        for queue in [false, true] {
            // Without a queue: from the click until the engine has answered.
            issue.queue = queue.then(|| Queue {
                state: "on".into(),
                at: Some(0),
                why: String::new(),
            });
            let mut marks = Marks::new();
            let rows = shown(std::slice::from_ref(&item), None, 100, &issue, &mut marks);
            assert_eq!(rows.len(), 2, "queue: {queue}");
            assert!(
                matches!(&rows[0], Block::Custom { id: 1, .. }),
                "the marker comes first"
            );
            assert!(
                matches!(&rows[1], Block::User { id: 1, text } if text.as_ref() == "Mind the tone.\nKeep it short."),
                "then the words, as any message of the user"
            );
            assert_eq!(
                (marks[&1].number, marks[&1].title.as_ref()),
                (1, "List the steps"),
                "the title is the first line alone"
            );
        }
        // What the app shows from the click on is the same text, so nothing changes or stands
        // twice when the engine has written it down.
        let said: SharedString = text.into();
        let mut marks = Marks::new();
        let before = shown(&[], Some(&said), 100, &issue, &mut marks);
        assert!(matches!(&before[0], Block::Custom { .. }) && matches!(&before[1], Block::User { .. }));
        let after = shown(std::slice::from_ref(&item), Some(&said), 100, &issue, &mut marks);
        assert_eq!(after.len(), 2, "said once");
    }

    #[test]
    fn what_started_a_queue_does_not_come_back_with_the_next_task() {
        let mut issue = planned();
        issue.queue = Some(Queue {
            state: "on".into(),
            at: Some(1),
            why: String::new(),
        });
        issue.run.state = "running".into();
        issue.run.mode = Some("work".into());
        let item = |kind: &str, text: &str, seq, at| ReviewItem {
            kind: kind.into(),
            text: text.into(),
            seq,
            at,
            ..Default::default()
        };
        // The run goes on: the first task ended, and the engine wrote the second one down.
        let items = [
            item("user", "Task 1: List the steps", 1, 110),
            item("assistant", "Listed.", 2, 130),
            item("user", "Task 2: Say who presses what", 3, 131),
        ];
        let said: SharedString = "Task 1: List the steps".into();
        assert!(noted(&items, &said, 100), "it is a row of this run, not the last one");
        let mut marks = Marks::new();
        let rows = shown(&items, Some(&said), 100, &issue, &mut marks);
        assert_eq!(rows.len(), 3, "the first task is not shown again at the end");
        assert!(matches!(rows.last(), Some(Block::Custom { id: 3, .. })));
        // And it is kept no longer once the conversation has it.
        assert_eq!(
            still_said(Some(said.clone()), None, true, noted(&items, &said, 100)),
            None
        );
        // The same words from before this run do not count: they are said once more.
        assert!(!noted(&items, &said, 120));
        assert!(!noted(&[], &said, 0));
    }

    fn planned() -> Issue {
        let task = |title: &str| PlanTask {
            title: title.into(),
            ..Default::default()
        };
        Issue {
            tasks: vec![task("List the steps"), task("Say who presses what")],
            ..Default::default()
        }
    }

    #[test]
    fn a_task_the_queue_sent_is_read_from_what_the_engine_wrote_down() {
        let mark = |number, title: &str, words: &str| {
            Some(TaskMark {
                number,
                title: title.to_string().into(),
                words: words.to_string().into(),
            })
        };
        // The row of a task, answered by a run of work.
        assert_eq!(task_mark("Task 1: List the steps", true), mark(1, "List the steps", ""));
        assert_eq!(
            task_mark("Task 2: Say who presses what\n", true),
            mark(2, "Say who presses what", "")
        );
        // The same words answered by a run that only reads, or by a plan run: the user typed
        // them, and they stay a message.
        assert_eq!(task_mark("Task 1: List the steps", false), None);
        assert_eq!(
            task_mark("Task 3: skip the migration, only add the column", false),
            None
        );
        // The plan as it is now is not asked: a task that got another title since, and a task
        // of an older plan that had more tasks, stay markers.
        assert_eq!(task_mark("Task 2: An older title", true), mark(2, "An older title", ""));
        assert_eq!(
            task_mark("Task 7: Of the plan before", true),
            mark(7, "Of the plan before", "")
        );
        // Words that came with it are the user's own, after an empty line.
        assert_eq!(
            task_mark("Task 1: List the steps\n\nMind the tone.\nKeep it short.", true),
            mark(1, "List the steps", "Mind the tone.\nKeep it short.")
        );
        // What the engine does not write stays what the user said, also in a run of work.
        for text in [
            "Task 0: None",
            "Task two: Say who presses what",
            "Task 2 Say who presses what",
            "Task 2: ",
            "task 2: Say who presses what",
            "Why is Task 2: so long?",
            "Task +2: Say who presses what",
            // A second line directly under the first: the engine leaves a line empty there.
            "Task 2: Say who presses what\nand do it today",
            "",
        ] {
            assert_eq!(task_mark(text, true), None, "{text:?}");
        }
    }

    /// A conversation as the engine writes it: every row of the user, then the row of the run
    /// that answers it with what the run does as its text.
    fn talked() -> Vec<ReviewItem> {
        let item = |kind: &str, text: &str, seq| ReviewItem {
            kind: kind.into(),
            text: text.into(),
            seq,
            at: 50,
            ..Default::default()
        };
        vec![
            item("user", "Why two steps?", 1),
            item("run", "discuss", 2),
            item("assistant", "Because.", 3),
            item("user", "Task 1: List the steps\n\nMind the tone.", 4),
            item("run", "work", 5),
            item("assistant", "Listed.", 6),
            item("user", "Task 2: Say who presses what", 7),
            item("run", "work", 8),
        ]
    }

    fn kinds(rows: &[Block]) -> Vec<(&'static str, u64)> {
        rows.iter()
            .map(|row| match row {
                Block::User { id, .. } => ("user", *id),
                Block::Text { id, .. } => ("text", *id),
                Block::Run { id, .. } => ("run", *id),
                Block::Custom { id, .. } => ("mark", *id),
                other => unreachable!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_task_of_the_queue_is_a_marker_row_and_no_message_of_the_user() {
        let mut issue = planned();
        issue.queue = Some(Queue {
            state: "on".into(),
            at: Some(1),
            why: String::new(),
        });
        let items = talked();
        let mut marks = Marks::new();
        let rows = shown(&items, None, 100, &issue, &mut marks);
        assert_eq!(
            kinds(&rows),
            [
                ("user", 1),
                ("run", 2),
                ("text", 3),
                ("mark", 4),
                ("user", 4),
                ("run", 5),
                ("text", 6),
                ("mark", 7),
                ("run", 8)
            ]
        );
        assert!(matches!(&rows[4], Block::User { text, .. } if text.as_ref() == "Mind the tone."));
        assert_eq!(marks.len(), 2);
        assert_eq!((marks[&4].number, marks[&7].number), (1, 2));
        assert_eq!(marks[&7].title.as_ref(), "Say who presses what");

        // What the app shows from the click on, before the engine wrote it down, is a marker too:
        // the run of work it started goes on.
        issue.run.state = "running".into();
        issue.run.mode = Some("work".into());
        let said: SharedString = "Task 2: Say who presses what".into();
        let rows = shown(&items[..6], Some(&said), 100, &issue, &mut marks);
        assert!(matches!(rows.last(), Some(Block::Custom { id: 7, .. })));
        assert_eq!(marks[&7].number, 2);
        // A marker that says something else is another row to the list.
        let renamed = TaskMark {
            title: "Another title".into(),
            ..marks[&7].clone()
        };
        assert_ne!(mark_version(&marks[&7]), mark_version(&renamed));

        // Another issue: the markers of the one before are gone.
        let rows = shown(&[], None, 0, &Issue::default(), &mut marks);
        assert!(rows.is_empty() && marks.is_empty());
    }

    #[test]
    fn what_the_user_typed_is_a_message_though_it_begins_like_a_task() {
        let item = |kind: &str, text: &str, seq, at| ReviewItem {
            kind: kind.into(),
            text: text.into(),
            seq,
            at,
            ..Default::default()
        };
        let typed = "Task 2: skip the migration, only add the column";
        let mut issue = planned();
        issue.queue = Some(Queue {
            state: "stopped".into(),
            at: Some(1),
            why: String::new(),
        });
        // The user typed it and sent it with "Ask": the run that answers only reads.
        let items = [
            item("user", "Task 1: List the steps", 1, 50),
            item("run", "work", 2, 50),
            item("assistant", "Listed.", 3, 60),
            item("user", typed, 4, 70),
            item("run", "discuss", 5, 70),
            item("assistant", "It is skipped.", 6, 80),
        ];
        let mut marks = Marks::new();
        let rows = shown(&items, None, 0, &issue, &mut marks);
        assert_eq!(
            kinds(&rows),
            [
                ("mark", 1),
                ("run", 2),
                ("text", 3),
                ("user", 4),
                ("run", 5),
                ("text", 6)
            ]
        );
        assert!(matches!(&rows[3], Block::User { text, .. } if text.as_ref() == typed));
        assert_eq!(marks.len(), 1, "the task the queue sent is the only marker");

        // From the click on, while the run that only reads is prepared: a message too.
        issue.run.state = "running".into();
        issue.run.mode = Some("discuss".into());
        let said: SharedString = typed.into();
        let rows = shown(&items[..3], Some(&said), 65, &issue, &mut marks);
        assert!(matches!(rows.last(), Some(Block::User { id: 4, .. })));
        // The row is written, the row of its run is not here yet: still a message.
        let rows = shown(&items[..4], None, 65, &issue, &mut marks);
        assert!(matches!(rows.last(), Some(Block::User { id: 4, .. })));
        // The same row while a run of work goes on that began before it was written: the row
        // of a task, a moment before the row of its run arrives.
        issue.run.mode = Some("work".into());
        let rows = shown(&items[..4], None, 65, &issue, &mut marks);
        assert!(matches!(rows.last(), Some(Block::Custom { id: 4, .. })));
        // A row from before the run that goes on was not started by it.
        let rows = shown(&items[..4], None, 75, &issue, &mut marks);
        assert!(matches!(rows.last(), Some(Block::User { id: 4, .. })));

        // An issue that never had a queue and has no tasks: the user typed these words and sent
        // them as work ("Start without a plan", "Continue work"). No list could have sent them.
        let typed = "Task 1: set up the repo";
        let mut bare = Issue::default();
        assert!(bare.queue.is_none() && bare.tasks.is_empty());
        let items = [
            item("user", typed, 1, 50),
            item("run", "work", 2, 50),
            item("assistant", "It is set up.", 3, 60),
        ];
        let rows = shown(&items, None, 0, &bare, &mut marks);
        assert_eq!(kinds(&rows), [("user", 1), ("run", 2), ("text", 3)]);
        assert!(matches!(&rows[0], Block::User { text, .. } if text.as_ref() == typed));
        assert!(marks.is_empty(), "no marker in an issue without a list");
        // From the click on, and while the row of its run is not here yet: a message too.
        bare.run.state = "running".into();
        bare.run.mode = Some("work".into());
        let said: SharedString = typed.into();
        let rows = shown(&[], Some(&said), 40, &bare, &mut marks);
        assert!(matches!(rows.last(), Some(Block::User { id: 1, .. })));
        let rows = shown(&items[..1], None, 40, &bare, &mut marks);
        assert!(matches!(rows.last(), Some(Block::User { id: 1, .. })));
        assert!(marks.is_empty());
        // The same rows in an issue that has tasks: the row of a task, as before.
        let rows = shown(&items, None, 0, &planned(), &mut marks);
        assert_eq!(kinds(&rows), [("mark", 1), ("run", 2), ("text", 3)]);
    }

    #[test]
    fn the_tasks_of_an_older_plan_stay_markers_when_a_new_plan_has_no_queue() {
        // A new plan was written in the conversation: the engine dropped the queue, and the new
        // list has other titles and fewer tasks.
        let issue = Issue {
            tasks: vec![PlanTask {
                title: "Do it all at once".into(),
                ..Default::default()
            }],
            worktree: Some("/work/shop-12".into()),
            ..Default::default()
        };
        assert!(issue.queue.is_none());
        let mut marks = Marks::new();
        let rows = shown(&talked(), None, 100, &issue, &mut marks);
        let marked: Vec<u64> = kinds(&rows)
            .into_iter()
            .filter(|row| row.0 == "mark")
            .map(|row| row.1)
            .collect();
        assert_eq!(marked, [4, 7], "both rows of the old plan are still markers");
        assert_eq!(marks[&7].title.as_ref(), "Say who presses what");
    }

    #[test]
    fn the_start_of_a_run_and_the_time_of_a_row_are_compared_in_one_unit() {
        // Numbers as an engine gives them: the start of the run in seconds, the rows in
        // milliseconds. The queue stopped in task 2 and was continued: the same words twice.
        let row = |seq, at| ReviewItem {
            kind: "user".into(),
            text: "Task 2: Work out the price with tax".into(),
            seq,
            at,
            ..Default::default()
        };
        let mut issue = planned();
        issue.run.started_at = 1_798_480_426;
        assert_eq!(began(&issue), 1_798_480_426_000);
        let said: SharedString = "Task 2: Work out the price with tax".into();
        let before = [row(5, 1_798_480_422_698)];
        assert!(
            !noted(&before, &said, began(&issue)),
            "the row of the first try is from before this run: the task is shown as sent again"
        );
        let both = [row(5, 1_798_480_422_698), row(8, 1_798_480_426_587)];
        assert!(noted(&both, &said, began(&issue)), "the row of this run");
    }

    #[test]
    fn what_was_kept_goes_when_the_run_has_written_its_row_whatever_it_says() {
        let row = |text: &str, seq, at| ReviewItem {
            kind: "user".into(),
            text: text.into(),
            seq,
            at,
            ..Default::default()
        };
        // The app showed the title it had; the engine sent the task under the title it has.
        let kept: SharedString = "Task 1: List the steps".into();
        let items = [row("Why?", 1, 50), row("Task 1: List every step", 3, 120)];
        assert!(!noted(&items, &kept, 100), "the words are not in the conversation");
        assert!(
            !written(&items, &kept, false, 100),
            "the engine has not answered the start: the row may be of the run before"
        );
        assert!(written(&items, &kept, true, 100), "the run has written its row");
        assert_eq!(still_said(Some(kept.clone()), None, true, true), None);
        // Before the run has written anything it is kept, also after the answer.
        assert!(!written(&items[..1], &kept, true, 100));
        assert!(!written(&[], &kept, true, 100));
        // The same words are found as before, answered or not.
        let same = [row("Task 1: List the steps", 3, 120)];
        assert!(written(&same, &kept, false, 100));
    }

    #[test]
    fn the_conversation_is_asked_for_while_a_proposal_for_a_task_is_written() {
        assert!(asks(false, false, false), "not here yet");
        assert!(!asks(true, false, false), "here, and nothing goes on");
        assert!(asks(true, true, false), "a model works on the issue");
        assert!(asks(true, false, true), "no run, but a proposal is on its way");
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

    #[test]
    fn a_finished_issue_shows_no_first_use_text() {
        let mut issue = Issue::default();
        issue.routes.discuss.provider = "Codex".into();
        assert_eq!(
            (opening(&issue).as_str(), how(&issue)),
            ("Talk this issue through with Codex", HOW)
        );
        for (status, title) in [("done", "This issue is done"), ("canceled", "This issue is canceled")] {
            issue.status = status.into();
            assert_eq!((opening(&issue).as_str(), how(&issue)), (title, HOW_FINISHED));
            assert!(!how(&issue).contains("start the work"));
        }
        // A model that answers in it now is named as in any other issue.
        issue.run.state = "running".into();
        assert_eq!(
            (opening(&issue).as_str(), how(&issue)),
            ("Codex is reading the issue", HOW)
        );
    }
}
