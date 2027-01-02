//! The loop: ask the model, carry out its calls, hand back what they gave, until it answers
//! without a call.

use super::again::Again;
use super::kept::Kept;
use super::prompt::{EMPTY, NEAR_LIMIT};
use super::Bench;
use crate::claude::input::clearable;
use crate::input::{Form, Head, Output, ToolCall};
use crate::llm::{Client, Event, Failure, Reply, Unanswered};
use crate::openai::input::cut_outputs;
use crate::process::Cancel;
use crate::review::ItemKind;
use crate::room::Room;
use crate::runtime::Halt;
use crate::text::cut;
use crate::Host;
use argus_providers::{Api, Heard, Tokens};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Requests of one turn, and how many before the last one the model is told to come to an end.
const REQUESTS: u32 = 120;
const LAST_REQUESTS: u32 = 8;
/// The same for its time.
const LAST_TIME: Duration = Duration::from_secs(150);
/// Calls that only read and run at the same time.
const AT_ONCE: usize = 6;
/// From 120,000 tokens on older outputs are left out. With less than twice what stays in them the
/// request is long for another reason, and the next one would have to be read anew as well. The
/// tools have smaller limits of their own for one output.
const USUAL: Room = Room {
    long: 120_000,
    stays: 60_000,
    output: 60_000,
};
/// Characters of an error.
const ERROR: usize = 4_000;
/// A text that is being written is told again after so long.
const TELL: Duration = Duration::from_millis(150);

pub(super) struct Turn<'a> {
    pub host: &'a dyn Host,
    pub client: Client,
    pub provider: Api,
    pub head: Head,
    pub kept: Kept,
    pub again: Again,
    pub bench: &'a dyn Bench,
    pub hear: &'a mut dyn FnMut(Heard),
    pub stop: Cancel,
    pub until: Instant,
    /// What the turn may use, input and output together, and what it has used.
    pub max_tokens: u64,
    pub tokens: Tokens,
    pub requests: u32,
    /// Calls so far: the ids of their steps.
    pub steps: u32,
}

/// The texts of an answer while it is written, for those who watch.
struct Says<'a> {
    hear: &'a mut dyn FnMut(Heard),
    request: u32,
    texts: BTreeMap<(bool, u64), Text>,
}

#[derive(Default)]
struct Text {
    text: String,
    told: Option<Instant>,
}

impl Says<'_> {
    fn tell(&mut self, thinks: bool, place: u64, text: String) {
        let id = format!("{}{}.{place}", if thinks { "r" } else { "t" }, self.request);
        (self.hear)(match thinks {
            true => Heard::Reasoning { id, text },
            false => Heard::Text { id, text },
        });
    }

    fn more(&mut self, thinks: bool, place: u64, more: &str) {
        let one = self.texts.entry((thinks, place)).or_default();
        one.text.push_str(more);
        if one.text.trim().is_empty() || one.told.is_some_and(|at| at.elapsed() < TELL) {
            return;
        }
        one.told = Some(Instant::now());
        let text = one.text.clone();
        self.tell(thinks, place, text);
    }

    fn hear(&mut self, event: Event) {
        match event {
            Event::Text(place, more) => self.more(false, place, &more),
            Event::Reasoning(place, more, paragraph) => {
                let begun = self.texts.get(&(true, place)).is_some_and(|one| !one.text.is_empty());
                self.more(true, place, if paragraph && begun { "\n\n" } else { "" });
                self.more(true, place, &more);
            }
            // The next attempt writes over what was heard of this one.
            Event::Again => self.texts.clear(),
        }
    }

    fn done(mut self, reply: &Reply) {
        for (place, kind, text) in &reply.said {
            if !text.trim().is_empty() {
                self.tell(*kind == ItemKind::Reasoning, *place, text.clone());
            }
        }
    }
}

/// One call, on a thread of its own.
fn carry_out(bench: &dyn Bench, call: &ToolCall, is_known: bool, stop: &Cancel) -> (Result<String, String>, Duration) {
    let since = Instant::now();
    let result = match &call.args {
        _ if stop.is_set() => Err("It was stopped before this call began.".to_string()),
        _ if !is_known => Err(format!("There is no tool called `{}`.", call.name)),
        Err(why) => Err(why.clone()),
        Ok(args) => bench.call(&call.name, args, stop.flag()),
    };
    (result, since.elapsed())
}

impl Turn<'_> {
    /// Returns the last message of the model.
    pub(super) fn run(&mut self, prompt: &str) -> Result<String, Halt> {
        self.say(prompt);
        let (mut warned, mut asked) = (false, false);
        while self.requests < REQUESTS {
            self.check_limits(&mut warned)?;
            let reply = self.ask()?;
            let seen = self.kept.items.len();
            self.kept.push(self.host, reply.items);
            if !reply.calls.is_empty() {
                let outputs = self.answer(&reply.calls);
                self.kept.push(self.host, self.kept.form.outputs(&outputs));
                if self.kept.stored.size > self.room().long && self.outputs(seen) >= 2 * self.room().stays {
                    self.leave_out(seen);
                }
                continue;
            }
            if let Some(why) = reply.early {
                return Err(Halt::Failed(why));
            }
            if reply.paused {
                continue;
            }
            let texts = reply.said.into_iter().rev();
            let said = texts
                .filter(|(_, kind, _)| *kind == ItemKind::Assistant)
                .map(|(.., text)| text);
            if let Some(said) = said.into_iter().find(|text| !text.trim().is_empty()) {
                return Ok(said);
            }
            if asked {
                return Err(Halt::Failed("The model gave no answer.".to_string()));
            }
            asked = true;
            self.say(EMPTY);
        }
        Err(Halt::Limit(format!("It had no answer after {REQUESTS} requests.")))
    }

    /// An output as the model gets it.
    fn in_room(&self, text: &str) -> String {
        let most = self.room().output;
        let more = text.chars().count().saturating_sub(most);
        let shorter = cut(text, most);
        if more == 0 || self.provider.window.is_none() {
            return shorter;
        }
        // It would take the first part for all of it.
        format!("{shorter}\n[Argus] {more} characters more are left out. Ask for a smaller part: other lines, or a narrower search.")
    }

    pub(super) fn room(&self) -> Room {
        Room::of(self.provider.window, USUAL)
    }

    fn say(&mut self, text: &str) {
        let message = self.kept.form.user_message(text);
        self.kept.push(self.host, vec![message]);
    }

    /// Stop before a request that would go past a limit, and say in time that one is near.
    fn check_limits(&mut self, warned: &mut bool) -> Result<(), Halt> {
        if self.stop.is_set() {
            return Err(Halt::Stopped);
        }
        let size = self.kept.stored.size;
        let left = self.max_tokens.saturating_sub(self.tokens.total());
        // A request costs at least what the last one read.
        if self.requests > 0 && left < size.max(1) {
            return Err(Halt::Limit(format!(
                "It reached the limit of {} tokens, which is in Settings > Code review.",
                self.max_tokens
            )));
        }
        let near = self.requests + LAST_REQUESTS >= REQUESTS
            || left < (self.max_tokens / 6).max(size.saturating_mul(3))
            || self.until.saturating_duration_since(Instant::now()) < LAST_TIME;
        if near && !*warned && self.requests > 0 {
            *warned = true;
            self.say(NEAR_LIMIT);
        }
        Ok(())
    }

    /// One answer of the model.
    fn ask(&mut self) -> Result<Reply, Halt> {
        loop {
            let (form, stored) = (self.kept.form, &self.kept.stored);
            let body = form.body(&self.head, &self.kept.items, stored.cleared, stored.retold);
            let body = body.map_err(anyhow::Error::from)?;
            self.requests += 1;
            let mut says = Says {
                hear: &mut *self.hear,
                request: self.requests,
                texts: BTreeMap::new(),
            };
            let answer = self
                .client
                .respond(&self.provider, body, &self.stop, &mut |event| says.hear(event));
            let Unanswered { why, tokens } = match answer {
                Ok(reply) => {
                    says.done(&reply);
                    self.tokens.add(reply.tokens);
                    self.kept.was_read(self.host, reply.size);
                    return Ok(reply);
                }
                Err(unanswered) => unanswered,
            };
            self.tokens.add(tokens);
            match why {
                Failure::Stopped => return Err(Halt::Stopped),
                Failure::NoSummary(_) if self.head.summary => self.head.summary = false,
                Failure::TooLong(why) => {
                    if !self.leave_out(form.last_calls(&self.kept.items)) {
                        return Err(Halt::Failed(why));
                    }
                }
                Failure::NoSummary(why) | Failure::Other(why) => return Err(Halt::Failed(why)),
            }
        }
    }

    /// Bytes of the outputs among the first `seen` items that the model still gets.
    fn outputs(&self, seen: usize) -> usize {
        let all = self.kept.form.exchanges(&self.kept.items[..seen]);
        all.iter()
            .skip(self.kept.stored.cleared)
            .map(|one| one.output.len())
            .sum()
    }

    /// Leave older outputs out of the first `seen` items. False when there is nothing to leave
    /// out any more.
    fn leave_out(&mut self, seen: usize) -> bool {
        let stays = self.room().stays;
        let changed = match self.kept.form {
            Form::Responses => {
                let items = &mut self.kept.items;
                let changed = cut_outputs(items, seen, stays) || cut_outputs(items, seen, 0);
                if changed {
                    self.kept.store_all(self.host);
                }
                changed
            }
            Form::Messages => {
                let read = &self.kept.items[..seen];
                let more = [stays, 0].map(|keep| clearable(read, keep));
                let more = more.into_iter().find(|count| *count > self.kept.stored.cleared);
                self.kept.stored.cleared = more.unwrap_or(self.kept.stored.cleared);
                more.is_some()
            }
        };
        if changed {
            let exchanges = self.kept.form.exchanges(&self.kept.items);
            self.again = Again::of(&exchanges, self.kept.stored.cleared);
        }
        changed
    }

    /// Carry out the calls of one answer: those that only read beside each other, each of the
    /// others alone and in its place.
    fn answer(&mut self, calls: &[ToolCall]) -> Vec<Output> {
        let mut outputs = Vec::with_capacity(calls.len());
        let mut rest = calls;
        while let Some(first) = rest.first() {
            let reads = |call: &&ToolCall| !self.bench.changes(&call.name);
            let many = match reads(&first) {
                true => rest.iter().take(AT_ONCE).take_while(reads).count(),
                false => 1,
            };
            let (now, later) = rest.split_at(many);
            outputs.extend(self.together(now));
            rest = later;
        }
        outputs
    }

    fn together(&mut self, calls: &[ToolCall]) -> Vec<Output> {
        let steps: Vec<(String, String, String)> = calls
            .iter()
            .map(|call| {
                self.steps += 1;
                let none = json!({});
                let (name, about) = self.bench.shown(&call.name, call.args.as_ref().unwrap_or(&none));
                (format!("c{}", self.steps), name, about)
            })
            .collect();
        for (id, name, args) in &steps {
            (self.hear)(Heard::Tool {
                id: id.clone(),
                name: name.clone(),
                args: args.clone(),
                output: None,
                ms: None,
                ok: true,
            });
        }
        let (bench, stop, head) = (self.bench, &self.stop, &self.head);
        let results: Vec<(Result<String, String>, Duration)> = std::thread::scope(|scope| {
            let threads: Vec<_> = calls
                .iter()
                .map(|call| scope.spawn(|| carry_out(bench, call, head.offers(&call.name), stop)))
                .collect();
            let failed = || (Err("The tool failed unexpectedly.".to_string()), Duration::ZERO);
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap_or_else(|_| failed()))
                .collect()
        });
        let mut outputs = Vec::with_capacity(calls.len());
        for ((call, (id, name, args)), (result, took)) in calls.iter().zip(steps).zip(results) {
            let (text, ok) = match result {
                Ok(text) => (self.in_room(&text), self.bench.went_well(&call.name, &text)),
                Err(why) => (format!("Error: {}", cut(&why, ERROR)), false),
            };
            let text = match &call.args {
                Ok(args) if ok => self.again.answer(&call.name, args, text),
                _ => text,
            };
            (self.hear)(Heard::Tool {
                id,
                name,
                args,
                output: Some(text.clone()),
                ms: Some(took.as_millis() as u64),
                ok,
            });
            outputs.push(Output {
                id: call.id.clone(),
                text,
                ok,
            });
        }
        outputs
    }
}
