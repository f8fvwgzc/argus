//! The agent's loop: ask the model, carry out its calls, hand back what they
//! gave, until it has nothing more to call. The rules that keep a review
//! honest and affordable are here, not in the prompt: the limits, the order,
//! and that a review without a verdict says so.

use crate::claims::{self, Text};
use crate::claude::input::clearable;
use crate::input::{Form, Head};
use crate::llm::{Client, Failure, Reply, Unanswered};
use crate::openai::input::cut_outputs;
use crate::process::Cancel;
use crate::prompt::{ANSWER_REMINDER, EMPTY_REMINDER, FINISH_REMINDER, LIMIT_REMINDER};
use crate::review::{Item, ItemKind, RunState};
use crate::room::Room;
use crate::session::Session;
use crate::steps::{answer, Rows};
use crate::tools::Bench;
use crate::{memory, prepare, HostRef, ProjectInfo};
use argus_providers::{Api, Tokens};
use serde_json::Value;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::time::Instant;

/// Requests of one run.
const MAX_STEPS: usize = 120;
/// Steps before that limit at which the agent is told to finish.
const LAST_STEPS: usize = 10;
/// Input tokens of a request from which on older tool outputs are cut, and the bytes of the newest
/// ones that such a cut leaves. The tools have limits of their own for one output.
const USUAL: Room = Room {
    long: 200_000,
    stays: 120_000,
    output: usize::MAX,
};

/// One run of the agent: a review, or the answer to a message.
pub(crate) struct Run<'a> {
    pub host: HostRef<'a>,
    pub client: Arc<Client>,
    pub session: Arc<Session>,
    pub project: ProjectInfo,
    pub form: Form,
    pub provider: Api,
    pub head: Head,
    /// What the whole review may use, input and output together.
    pub max_tokens: u64,
    pub cancel: Cancel,
    /// The run answers a message; else it is the review itself.
    pub chat: bool,
    /// The message is a question without a change under review: nothing is
    /// left of the run but its answer.
    pub question: bool,
    /// The conversation.
    pub input: Vec<Value>,
    /// Who answered last, when it was not the model that was asked.
    pub other_model: Option<String>,
}

/// Why a run ended without being done.
pub(crate) enum Halt {
    Stopped,
    /// A limit; the sentence says which, and how to go on.
    Limit(String),
    Failed(String),
}

impl From<anyhow::Error> for Halt {
    fn from(error: anyhow::Error) -> Halt {
        Halt::Failed(format!("{error:#}"))
    }
}

/// Carry out `run` on a thread of its own. The caller has set the review to
/// running.
pub(crate) fn start(mut run: Run<'static>) {
    std::thread::spawn(move || {
        let end = catch_unwind(AssertUnwindSafe(|| run.review()))
            .unwrap_or_else(|_| Err(Halt::Failed("the agent failed unexpectedly".to_string())));
        if let Err(halt) = end {
            run.halt(halt);
        }
    });
}

impl<'a> Run<'a> {
    /// Begin the review, or go on with it.
    fn review(&mut self) -> Result<(), Halt> {
        let stored = self.session.load_input(self.host.get())?;
        self.input = self.form.adopt(stored.clone());
        if self.input != stored {
            self.session.store_input(self.host.get(), 0, &self.input);
        }
        let bench = if self.input.is_empty() {
            let (bench, message) = prepare::first(self)?;
            self.say(&message);
            bench
        } else {
            prepare::again(self)?
        };
        let told = self.form.start_of(&self.head);
        self.session.change(self.host.get(), |s| {
            s.private.retold |= s.private.began.is_some() && s.private.told != told;
            s.private.told = told;
        });
        self.push(self.form.repairs(&self.input));
        self.work(bench).map(drop)
    }

    /// The loop. Returns the last message of the model.
    pub(crate) fn work(&mut self, mut bench: Bench<'a>) -> Result<String, Halt> {
        let since = Instant::now();
        let mut warned = false;
        let mut asked = false;
        for step in 0..MAX_STEPS {
            self.cancel.check()?;
            bench.asked_by_user |= self.take_messages();
            self.check_limits(step, &mut warned)?;
            let (mut reply, mut tokens) = self.ask()?;
            let seen = self.input.len();
            self.push(reply.items);
            let said = reply
                .said
                .into_iter()
                .rev()
                .find(|(_, kind, _)| *kind == ItemKind::Assistant);
            let said = said.map(|(.., text)| text).unwrap_or_default();
            if !reply.calls.is_empty() {
                for call in reply.calls.iter_mut().filter(|call| !self.head.offers(&call.name)) {
                    call.args = Err(format!("there is no tool called `{}`", call.name));
                }
                let answered = answer(&bench, &self.session, &reply.calls, tokens.take());
                self.push(self.form.outputs(&answered.outputs));
                if answered.finished {
                    memory::remember(
                        self.host.get(),
                        &self.session.review(),
                        &bench.changes,
                        since.elapsed().as_millis() as u64,
                    );
                }
                // The review is done; another request would only say so again.
                if answered.finished && !self.chat && self.close() {
                    return Ok(said);
                }
                if self.session.with_state(|s| s.private.size) > self.room().long {
                    self.cut(seen);
                }
                continue;
            }
            if let Some(why) = reply.early {
                return Err(Halt::Failed(format!("{why}; {}", self.way_on())));
            }
            if reply.paused {
                continue;
            }
            let (finished, more) = self.session.with_state(|s| (s.private.finished, !s.pending.is_empty()));
            let done = if self.chat { !said.trim().is_empty() } else { finished };
            let (reminder, gave_up) = match self.chat {
                true => (EMPTY_REMINDER, "the model gave no answer; ask again"),
                false => (
                    FINISH_REMINDER,
                    "the agent ended without a verdict; what it reported so far is above",
                ),
            };
            if done || more {
                if self.chat && !self.question && !said.trim().is_empty() {
                    self.check_answer(&bench);
                }
                if self.close() {
                    return Ok(said);
                }
            } else if asked {
                return Err(Halt::Failed(gave_up.to_string()));
            } else {
                asked = true;
                self.say(reminder);
            }
        }
        Err(Halt::Limit(format!(
            "the agent stopped after {MAX_STEPS} steps; {}",
            self.way_on()
        )))
    }

    /// What helps after a run that ended too early. A review goes on with the
    /// next message; a question starts anew.
    fn way_on(&self) -> &'static str {
        match self.question {
            true => "ask for less at once",
            false => "send a message to go on",
        }
    }

    /// Add a message of the user, or of Argus, to the conversation.
    pub(crate) fn say(&mut self, text: &str) {
        self.push(vec![self.form.user_message(text)]);
    }

    /// Begin with a question; see [`Form::question`].
    pub(crate) fn put(&mut self, question: &str) {
        self.push(vec![self.form.question(question)]);
    }

    /// Add items to the conversation, here and in the database.
    fn push(&mut self, items: Vec<Value>) {
        self.session.store_input(self.host.get(), self.input.len(), &items);
        self.input.extend(items);
    }

    /// Hand over what the user wrote since the last request. Returns true when
    /// there was something.
    fn take_messages(&mut self) -> bool {
        let messages = self.session.with_state(|s| std::mem::take(&mut s.pending));
        if messages.is_empty() {
            return false;
        }
        let news = self
            .session
            .change(self.host.get(), |s| std::mem::take(&mut s.private.news));
        for text in news.iter().chain(&messages) {
            self.say(text);
        }
        true
    }

    fn room(&self) -> Room {
        Room::of(self.provider.window, USUAL)
    }

    /// Stop before a request that would go past a limit, and say in time that
    /// one is near.
    fn check_limits(&mut self, step: usize, warned: &mut bool) -> Result<(), Halt> {
        let (used, size, finished) = self
            .session
            .with_state(|s| (s.review.tokens.total(), s.private.size, s.private.finished));
        let left = self.max_tokens.saturating_sub(used);
        // A request costs at least what the last one read.
        if left < size.max(1) {
            let again = if self.question {
                "ask again"
            } else {
                "send a message to go on"
            };
            return Err(Halt::Limit(format!(
                "the limit of {} tokens is reached; raise it in Settings > Code review, then {again}",
                self.max_tokens
            )));
        }
        let near = step + LAST_STEPS >= MAX_STEPS || left < (self.max_tokens / 5).max(size.saturating_mul(3));
        let reminder = match (self.question, self.chat || finished) {
            (true, _) => Some(ANSWER_REMINDER),
            (false, false) => Some(LIMIT_REMINDER),
            (false, true) => None,
        };
        if let Some(reminder) = reminder.filter(|_| near && !*warned && used > 0) {
            *warned = true;
            self.say(reminder);
        }
        Ok(())
    }

    /// One answer of the model, shown while it is written. Returns it with
    /// its tokens, when no row of the chat has taken them.
    fn ask(&mut self) -> Result<(Reply, Option<Tokens>), Halt> {
        loop {
            let (cleared, retold) = self.session.with_state(|s| (s.private.cleared, s.private.retold));
            let body = self.form.body(&self.head, &self.input, cleared, retold);
            let body = body.map_err(anyhow::Error::from)?;
            let mut rows = Rows::new(self.host.get(), &self.session);
            let answer = self
                .client
                .respond(&self.provider, body, &self.cancel, &mut |event| rows.hear(event));
            let Unanswered { why, tokens } = match answer {
                Ok(reply) => {
                    let mut tokens = Some(reply.tokens);
                    rows.done(&reply, &mut tokens);
                    self.session.change(self.host.get(), |s| {
                        s.review.tokens.add(reply.tokens);
                        s.private.size = reply.size;
                        s.private.began.get_or_insert_with(|| s.review.pick());
                    });
                    self.name_other(&reply);
                    return Ok((reply, tokens));
                }
                Err(unanswered) => unanswered,
            };
            // What was heard of it is over, also when another request follows.
            self.session.close_rows(self.host.get());
            if tokens != Tokens::default() {
                self.session.change(self.host.get(), |s| s.review.tokens.add(tokens));
            }
            match why {
                Failure::Stopped => return Err(Halt::Stopped),
                Failure::NoSummary(_) if self.head.summary => self.head.summary = false,
                Failure::TooLong(why) => {
                    if !self.cut(self.form.last_calls(&self.input)) {
                        let less = match self.question {
                            true => "Ask for less",
                            false => "Review a smaller change",
                        };
                        return Err(Halt::Failed(format!(
                            "{why}. {less}, or pick a model that reads more at once"
                        )));
                    }
                }
                Failure::NoSummary(why) | Failure::Other(why) => return Err(Halt::Failed(why)),
            }
        }
    }

    /// Look up which files, lines and names of the last answer are not there.
    /// It is noted with the answer for the person; the model is not told. Done
    /// before the run ends, because the app stops asking then.
    fn check_answer(&self, bench: &Bench) {
        let Some((seq, text, asked)) = self.session.last_said() else {
            return;
        };
        let review = self.session.review();
        let fixes = review.findings.iter().map(|f| f.fix.as_str());
        let proposed: Vec<&str> = fixes.chain(asked.iter().map(String::as_str)).collect();
        let answer = vec![Text {
            part: "answer",
            text: &text,
        }];
        let Some(claims) = claims::check_safely(bench, &[answer], &proposed).pop() else {
            return;
        };
        let host = self.host.get();
        self.session.change(host, |s| s.private.chat.add(&claims));
        self.session.update(host, seq, |item| item.claims = Some(claims));
    }

    /// Say in the chat that another model took over: the one that was asked
    /// declined. Its name is said once, not with every answer.
    fn name_other(&mut self, reply: &Reply) {
        if self.other_model != reply.other_model {
            if let Some(other) = &reply.other_model {
                let mut item = Item::new(ItemKind::Tool, "");
                item.tool = Some("other_model".to_string());
                item.args = Some(format!("{other} answered, because {} declined", self.head.model));
                self.session.add(self.host.get(), item);
            }
            self.other_model.clone_from(&reply.other_model);
        }
    }

    /// Cut old tool outputs among the first `seen` items, all in one go: each
    /// cut makes the provider read the conversation anew.
    fn cut(&mut self, seen: usize) -> bool {
        let keep = self.room().stays;
        match self.form {
            Form::Responses => {
                let changed = cut_outputs(&mut self.input, seen, keep) || cut_outputs(&mut self.input, seen, 0);
                if changed {
                    self.session.store_input(self.host.get(), 0, &self.input);
                }
                changed
            }
            Form::Messages => {
                let read = &self.input[..seen];
                self.session.change(self.host.get(), |s| {
                    let more = [keep, 0].map(|keep| clearable(read, keep));
                    let more = more.into_iter().find(|n| *n > s.private.cleared);
                    s.private.cleared = more.unwrap_or(s.private.cleared);
                    more.is_some()
                })
            }
        }
    }

    /// End the run, unless the user wrote something meanwhile.
    fn close(&self) -> bool {
        self.session.change(self.host.get(), |s| {
            if !s.pending.is_empty() {
                return false;
            }
            s.review.state = RunState::Idle;
            s.review.error = None;
            s.cancel = None;
            true
        })
    }

    /// The run ended before it was done: say why, in the chat and in the review.
    fn halt(&mut self, halt: Halt) {
        let host = self.host.clone();
        self.session.close_rows(host.get());
        // Messages nobody answered belong to the conversation, after the calls
        // that are still open. Without a conversation yet they wait: the next
        // run starts with the first message.
        if !self.input.is_empty() {
            self.push(self.form.repairs(&self.input));
            self.take_messages();
        }
        // A step that was stopped fails with an error of its own.
        let halt = if self.cancel.is_set() { Halt::Stopped } else { halt };
        let (state, error) = match halt {
            Halt::Stopped => (RunState::Stopped, None),
            Halt::Limit(why) => (RunState::Stopped, Some(why)),
            Halt::Failed(why) => (RunState::Failed, Some(self.provider.key.redact(&why))),
        };
        if let Some(why) = &error {
            let mut item = Item::new(ItemKind::Error, why.clone());
            item.ok = false;
            self.session.add(host.get(), item);
        }
        self.session.change(host.get(), |s| {
            s.review.state = state;
            s.review.error = error;
            s.cancel = None;
        });
    }
}
