//! What the daemon said about one chat so far. It is asked for what is new since the last answer
//! (`rev`); another `epoch` means that it counts anew and has sent everything again.

use crate::api::chat::{AgentCommand, ChatDetail, PlanStep, Question, Thread, thread_after_path, thread_path};
use crate::api::reviewer::ReviewItem;
use crate::ui::items;

/// One chat as it is known here.
#[derive(Debug, Default)]
pub struct Follow {
    pub thread: Option<Thread>,
    pub items: Vec<ReviewItem>,
    pub questions: Vec<Question>,
    pub plan: Vec<PlanStep>,
    /// There are turns before the first item.
    pub older: bool,
    left: Vec<AgentCommand>,
    rev: i64,
    epoch: String,
}

/// What an answer changed in the rows of the conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Nothing,
    /// There are more rows, or some look different.
    More,
    /// All rows are other ones.
    Anew,
}

impl Follow {
    /// Everything the first time, then what is new.
    pub fn path(&self, id: &str) -> String {
        if self.epoch.is_empty() {
            thread_path(id)
        } else {
            thread_after_path(id, self.rev, &self.epoch)
        }
    }

    /// The chat as `listed`, the version of the list or the status, or else as the last answer has
    /// it. The limit of its project is only in the answers about this one chat.
    pub fn chat(&self, listed: Option<&Thread>) -> Option<Thread> {
        let own = self.thread.as_ref();
        let limit = own.and_then(|own| own.compact_limit);
        listed.or(own).map(|chat| Thread {
            compact_limit: limit,
            ..chat.clone()
        })
    }

    /// Something was answered already.
    pub fn is_loaded(&self) -> bool {
        self.thread.is_some()
    }

    pub fn take(&mut self, detail: ChatDetail) -> News {
        let anew = self.is_loaded() && detail.epoch != self.epoch;
        if anew {
            self.items.clear();
            self.rev = 0;
        }
        let changed = !self.is_loaded()
            || !detail.items.is_empty()
            || detail.questions != self.questions
            || detail.older != self.older;
        self.epoch = detail.epoch;
        self.rev = self.rev.max(detail.rev);
        self.questions = detail.questions;
        self.plan = detail.plan;
        self.left = detail.left;
        self.older = detail.older;
        items::merge(&mut self.items, detail.items);
        self.thread = Some(detail.thread);
        match (anew, changed) {
            (true, _) => News::Anew,
            (false, true) => News::More,
            (false, false) => News::Nothing,
        }
    }

    /// Something in the conversation is going on, and its time moves.
    pub fn is_moving(&self) -> bool {
        self.items.iter().any(|i| i.running)
    }

    /// The rows to show. A step that Codex asks about is open but has not begun: the card with the
    /// question stands for it. The steps of an agent have no rows here.
    pub fn rows(&self) -> impl Iterator<Item = &ReviewItem> {
        let mut asked: Vec<i64> = Vec::new();
        for question in self.questions.iter().filter(|q| q.asked_by().is_none()) {
            let of_turn = self.turn().filter(|i| i.running && is_about(question, i));
            let last = of_turn.map(|i| i.seq).find(|seq| !asked.contains(seq));
            asked.extend(last);
        }
        self.items.iter().filter(move |i| !asked.contains(&i.seq))
    }

    /// The commands that go on after their turn, like a server that was started to try something, each
    /// with the agent that started it when it was not the chat itself.
    pub fn commands(&self) -> Vec<(Option<&str>, &str)> {
        let rests = self.thread.as_ref().is_some_and(|chat| !chat.is_active());
        let own = self.items.iter().filter(|i| i.running && i.kind == "tool");
        let own = own.map(|i| (None, i.args.as_deref().unwrap_or_default()));
        let left = self.left.iter();
        let left = left.map(|left| (Some(left.agent.as_str()), left.command.as_str()));
        own.chain(left).filter(|_| rests).collect()
    }

    /// The rows since the last turn ended, the newest first.
    fn turn(&self) -> impl Iterator<Item = &ReviewItem> {
        self.items.iter().rev().take_while(|i| i.kind != "run")
    }

    /// When the turn that runs began, in milliseconds; `None` while it has no rows yet.
    pub fn turn_began(&self) -> Option<i64> {
        self.turn().last().map(|i| i.at).filter(|at| *at > 0)
    }

    /// The turn that runs has nothing but the message yet.
    pub fn has_no_words(&self) -> bool {
        self.turn().all(|i| matches!(i.kind.as_str(), "user" | "note"))
    }

    /// The conversation says itself why the last turn failed.
    pub fn ends_with_error(&self) -> bool {
        let last = self.items.iter().rfind(|i| i.kind != "run");
        last.is_some_and(|i| i.kind == "error")
    }
}

/// True when Codex can mean this step with its question.
fn is_about(question: &Question, item: &ReviewItem) -> bool {
    let tool = item.tool.as_deref().unwrap_or_default();
    match question.kind.as_str() {
        "command" => matches!(tool, "shell" | "read_file" | "search_code"),
        "edit" => tool == "edit",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(seq: i64, rev: i64, text: &str, running: bool) -> ReviewItem {
        ReviewItem {
            seq,
            rev,
            kind: "assistant".into(),
            text: text.into(),
            running,
            ..Default::default()
        }
    }

    fn answer(state: &str, epoch: &str, rev: i64, items: Vec<ReviewItem>) -> ChatDetail {
        ChatDetail {
            thread: Thread {
                id: "t1".into(),
                state: state.into(),
                ..Default::default()
            },
            items,
            rev,
            epoch: epoch.into(),
            ..Default::default()
        }
    }

    fn texts(follow: &Follow) -> Vec<&str> {
        follow.items.iter().map(|i| i.text.as_str()).collect()
    }

    #[test]
    fn the_limit_of_its_project_stays_with_the_chat() {
        let mut follow = Follow::default();
        assert!(follow.chat(None).is_none());
        let mut first = answer("idle", "e1", 1, Vec::new());
        first.thread.compact_limit = Some(100_000);
        follow.take(first);
        let listed = answer("running", "", 0, Vec::new()).thread;
        let chat = follow.chat(Some(&listed)).unwrap();
        assert_eq!((chat.state.as_str(), chat.compact_limit), ("running", Some(100_000)));
        // The project has none any more.
        follow.take(answer("idle", "e1", 1, Vec::new()));
        assert_eq!(follow.chat(Some(&listed)).unwrap().compact_limit, None);
    }

    #[test]
    fn only_what_is_new_is_asked_for_and_put_in_its_place() {
        let mut follow = Follow::default();
        assert_eq!(follow.path("t1"), "chat/t1");
        let first = vec![item(1, 1, "Why?", false), item(2, 2, "Beca", true)];
        assert_eq!(follow.take(answer("running", "e1", 2, first)), News::More);
        assert_eq!(follow.path("t1"), "chat/t1?after=2&epoch=e1");
        assert!(follow.is_moving());

        // The answer grew, and one came after it.
        let news = vec![item(2, 5, "Because", false), item(3, 4, "And", true)];
        assert_eq!(follow.take(answer("running", "e1", 5, news)), News::More);
        assert_eq!(texts(&follow), ["Why?", "Because", "And"]);
        assert_eq!(follow.take(answer("running", "e1", 5, Vec::new())), News::Nothing);
        assert_eq!(texts(&follow).len(), 3, "nothing new takes nothing away");
        assert_eq!(follow.path("t1"), "chat/t1?after=5&epoch=e1");
    }

    #[test]
    fn a_daemon_that_counts_anew_sends_everything_again() {
        let mut follow = Follow::default();
        let first = vec![item(1, 40, "Why?", false), item(7, 41, "Because", false)];
        follow.take(answer("idle", "e1", 41, first));
        // The same conversation has other numbers after a restart.
        let again = vec![item(1, 1, "Why?", false), item(2, 2, "Because", false)];
        assert_eq!(follow.take(answer("idle", "e2", 2, again)), News::Anew);
        assert_eq!(texts(&follow), ["Why?", "Because"]);
        assert_eq!(follow.path("t1"), "chat/t1?after=2&epoch=e2", "the old number is gone");
    }

    fn step(seq: i64, rev: i64, tool: &str, running: bool) -> ReviewItem {
        ReviewItem {
            kind: "tool".into(),
            tool: Some(tool.into()),
            ..item(seq, rev, "", running)
        }
    }

    #[test]
    fn a_turn_has_no_words_until_the_agent_says_or_does_something() {
        let row = |seq, kind: &str| ReviewItem {
            kind: kind.into(),
            ..item(seq, seq, "", false)
        };
        let mut follow = Follow::default();
        let before = vec![row(1, "user"), row(2, "assistant"), row(3, "run"), row(4, "user")];
        follow.take(answer("running", "e1", 4, before));
        assert!(follow.has_no_words(), "the answer above belongs to the turn before");
        follow.take(answer("running", "e1", 5, vec![row(5, "note")]));
        assert!(follow.has_no_words());
        follow.take(answer("running", "e1", 6, vec![row(6, "tool")]));
        assert!(!follow.has_no_words());
    }

    #[test]
    fn a_command_goes_on_after_its_turn() {
        let command = |rev, running| ReviewItem {
            args: Some("npm run dev".into()),
            ..step(1, rev, "shell", running)
        };
        let mut follow = Follow::default();
        let first = vec![command(1, true), item(2, 2, "It runs on port 5173.", false)];
        follow.take(answer("running", "e1", 2, first));
        assert!(follow.commands().is_empty(), "it is part of the turn");
        follow.take(answer("idle", "e1", 2, Vec::new()));
        assert_eq!(follow.commands(), [(None, "npm run dev")]);
        follow.take(answer("idle", "e1", 3, vec![command(3, false)]));
        assert!(follow.commands().is_empty());
    }

    #[test]
    fn a_command_of_an_agent_goes_on_too() {
        let left = |state: &str, commands: &[&str]| {
            let left = commands.iter().map(|command| AgentCommand {
                agent: "helper".into(),
                command: command.to_string(),
            });
            ChatDetail {
                left: left.collect(),
                ..answer(state, "e1", 1, Vec::new())
            }
        };
        let mut follow = Follow::default();
        follow.take(left("running", &["npm run dev"]));
        assert!(follow.commands().is_empty(), "the chat still works");
        follow.take(left("idle", &["npm run dev", "npm test"]));
        assert_eq!(
            follow.commands(),
            [(Some("helper"), "npm run dev"), (Some("helper"), "npm test")]
        );
        follow.take(left("idle", &[]));
        assert!(follow.commands().is_empty(), "every answer has them all");
    }

    #[test]
    fn a_step_that_codex_asks_about_is_not_shown_as_running() {
        let seqs = |follow: &Follow| follow.rows().map(|i| i.seq).collect::<Vec<_>>();
        let question = |id: &str, kind: &str| Question {
            id: id.into(),
            kind: kind.into(),
            ..Default::default()
        };
        let mut follow = Follow::default();
        let run = ReviewItem {
            kind: "run".into(),
            ..item(2, 2, "", false)
        };
        let steps = [("shell", 3), ("shell", 4), ("edit", 5), ("search_symbols", 6)];
        let steps = steps.map(|(tool, seq)| step(seq, seq, tool, true));
        let first = [vec![step(1, 1, "shell", true), run], steps.to_vec()].concat();
        follow.take(answer("running", "e1", 6, first));
        assert_eq!(seqs(&follow), [1, 2, 3, 4, 5, 6]);

        let mut asks = answer("waiting", "e1", 6, Vec::new());
        asks.questions = vec![question("q1", "command"), question("q2", "mcp")];
        assert_eq!(follow.take(asks), News::More, "a question alone changes the rows");
        assert_eq!(seqs(&follow), [1, 2, 3, 5, 6], "the newest command");

        let mut asks = answer("waiting", "e1", 6, Vec::new());
        asks.questions = ["command", "command", "command", "edit"]
            .map(|kind| question(kind, kind))
            .to_vec();
        follow.take(asks);
        assert_eq!(seqs(&follow), [1, 2, 6], "never one of an earlier turn");
        follow.take(answer("running", "e1", 6, Vec::new()));
        assert_eq!(seqs(&follow), [1, 2, 3, 4, 5, 6]);

        let mut asks = answer("waiting", "e1", 6, Vec::new());
        asks.questions = vec![Question {
            agent: Some("helper".into()),
            ..question("q4", "command")
        }];
        follow.take(asks);
        assert_eq!(seqs(&follow), [1, 2, 3, 4, 5, 6], "the command of an agent has no row");
    }

    #[test]
    fn a_turn_is_what_comes_after_the_last_run() {
        let row = |seq, kind: &str, at| ReviewItem {
            kind: kind.into(),
            at,
            ..item(seq, seq, "", false)
        };
        let mut follow = Follow::default();
        assert_eq!(follow.turn_began(), None);
        let first = vec![row(1, "user", 100), row(2, "error", 150), row(3, "run", 200)];
        follow.take(answer("failed", "e1", 3, first));
        assert_eq!(follow.turn_began(), None, "the next one has not begun");
        assert!(follow.ends_with_error());
        // A second message went into the turn while it ran.
        let next = vec![row(4, "user", 300), row(5, "assistant", 310), row(6, "user", 400)];
        follow.take(answer("running", "e1", 6, next));
        assert_eq!(follow.turn_began(), Some(300));
        assert!(!follow.ends_with_error());
    }

    #[test]
    fn a_question_stands_until_the_daemon_takes_it_away() {
        let mut follow = Follow::default();
        let mut asks = answer("waiting", "e1", 3, Vec::new());
        asks.questions = vec![Question {
            id: "q1".into(),
            ..Default::default()
        }];
        follow.take(asks);
        assert_eq!(follow.questions.len(), 1);
        follow.take(answer("running", "e1", 4, Vec::new()));
        assert!(follow.questions.is_empty());
    }
}
