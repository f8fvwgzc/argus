//! Argus's own agent for work on code: a short text of rules, a few tools, and a loop that asks
//! a model behind an API until nothing is left to do.
//!
//! Each request of the loop has the whole conversation in it again. A provider charges much less
//! for what it has read before, and nothing makes up for what is there twice. So the agent is
//! built around two rules: a request begins with the bytes of the one before it, and nothing is
//! read into the conversation that is in it already.
//!
//! | Part | What it does |
//! |---|---|
//! | `prompt` | what the model is told: the same bytes for every turn of a kind |
//! | `turn` | the loop |
//! | `kept` | the conversation in the database, to go on in later |
//! | `again` | what the model asks for again though it has it |
//!
//! What the tools do is the caller's ([`Bench`]): files of this computer or of another one.

mod again;
mod kept;
mod prompt;
#[cfg(test)]
mod tests;
mod turn;

use crate::input::{Form, Head};
use crate::llm::Client;
use crate::process::Cancel;
use crate::runtime::Halt;
use crate::{settings, Host};
use again::Again;
use argus_providers::{Heard, Tokens};
pub use argus_providers::{WorkAsk, WorkEnd, Worked};
use kept::Kept;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};
use turn::Turn;

/// How often it is looked whether the turn has to end.
const TICK: Duration = Duration::from_millis(50);

/// What the agent works with: the files of one turn, here or at another computer.
pub trait Bench: Sync {
    /// The tools as MCP lists them (`name`, `description`, `inputSchema`). Every request begins
    /// with them, so they are the same bytes for every turn of a kind.
    fn tools(&self) -> Vec<Value>;

    /// Carry out one call. What went wrong is a sentence for the model. Calls that change
    /// nothing come several at a time. It returns soon once `stop` is set.
    fn call(&self, tool: &str, args: &Value, stop: &AtomicBool) -> Result<String, String>;

    /// Whether this tool changes something, or may: such a call runs alone and in its order.
    fn changes(&self, tool: &str) -> bool;

    /// Give answers of about `bytes` at most, where a tool can: the model has room for no more.
    fn narrow(&self, _bytes: usize) {}

    /// Whether a call came to what was wanted: a command can run and fail.
    fn went_well(&self, _tool: &str, _answer: &str) -> bool {
        true
    }

    /// A call for the people who watch: the name of the step, and what it is about.
    fn shown(&self, tool: &str, args: &Value) -> (String, String);
}

/// Do one turn. It returns when the turn is over; `hear` gets what the model says and does.
pub fn work(host: &dyn Host, ask: WorkAsk, bench: &dyn Bench, hear: &mut dyn FnMut(Heard)) -> Worked {
    let offered = bench.tools();
    let has = |name: &str| offered.iter().any(|tool| tool["name"] == name);
    let form = Form::of(&ask.pick);
    let mut head = Head {
        model: ask.pick.model.clone(),
        effort: ask.pick.effort.clone(),
        summary: true,
        cache_key: String::new(),
        instructions: prompt::instructions(has("edit_file"), has("run_command")),
        tools: offered.iter().map(function).collect(),
    };
    let start = form.start_of(&head);
    let kept = match &ask.thread {
        Some(thread) => Kept::again(host, thread, &ask.pick, start),
        None => Some(Kept::new(host, &ask.pick, start)),
    };
    let ended = |thread: Option<String>, why: Option<String>| Worked {
        thread_lost: thread.is_none(),
        thread,
        end: WorkEnd::Failed,
        answer: None,
        why,
        tokens: Tokens::default(),
        requests: 0,
    };
    let Some(kept) = kept else {
        kept::forget(host, ask.thread.as_deref());
        return ended(None, None);
    };
    let provider = match host.providers().api_for(&ask.pick) {
        Ok(provider) => provider,
        Err(error) => return ended(Some(kept.thread), Some(format!("{error:#}"))),
    };
    // All requests of a conversation go where its cache is.
    head.cache_key.clone_from(&kept.thread);
    let until = Instant::now() + ask.limit;
    let mut turn = Turn {
        host,
        client: Client::new(),
        provider: provider.clone(),
        head,
        again: Again::of(&form.exchanges(&kept.items), kept.stored.cleared),
        kept,
        bench,
        hear,
        stop: Cancel::default(),
        until,
        max_tokens: match provider.window {
            // Nobody pays for the tokens of a model of this computer.
            Some(_) => u64::MAX,
            None => settings::max_tokens(&host.data_dir()),
        },
        tokens: Tokens::default(),
        requests: 0,
        steps: 0,
    };
    if turn.provider.window.is_some() {
        // What the tools write around their text has room too.
        bench.narrow(turn.room().output * 9 / 10);
    }
    let stop = turn.stop.clone();
    let (over, waits) = channel::<()>();
    let (end, late) = std::thread::scope(|scope| {
        let cancel = &ask.cancel;
        let watch = scope.spawn(move || loop {
            match waits.recv_timeout(TICK) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => return false,
            }
            let late = Instant::now() >= until;
            if late || cancel.load(Ordering::SeqCst) {
                stop.cancel();
                return late;
            }
        });
        // It goes away with this scope also when the turn fails unexpectedly: else the one
        // who watches would be waited for.
        let over = over;
        let end = turn.run(&ask.prompt);
        drop(over);
        (end, watch.join().unwrap_or(false))
    });
    let stopped = || (WorkEnd::Stopped, None, Some("It was stopped.".to_string()));
    let (end, answer, why) = match end {
        Ok(answer) => (WorkEnd::Answered, Some(answer), None),
        // A step that was stopped fails with an error of its own.
        Err(_) if late => (WorkEnd::TimedOut, None, Some("It took too long.".to_string())),
        Err(_) if turn.stop.is_set() => stopped(),
        Err(Halt::Stopped) => stopped(),
        Err(Halt::Limit(why) | Halt::Failed(why)) => (WorkEnd::Failed, None, Some(provider.key.redact(&why))),
    };
    Worked {
        thread: Some(turn.kept.thread),
        thread_lost: false,
        end,
        answer,
        why,
        tokens: turn.tokens,
        requests: turn.requests,
    }
}

/// Whether a turn with the model of `pick` can go on in the conversation `thread`. Else what it
/// is about has to be told from the beginning.
pub fn goes_on(host: &dyn Host, thread: &str, pick: &argus_providers::Use) -> bool {
    kept::goes_on(host, thread, pick)
}

/// Input tokens of the last request in the conversation `thread`.
pub fn size_of(host: &dyn Host, thread: &str) -> Option<u64> {
    kept::size_of(host, thread)
}

/// Forget the conversation `thread`, and with it those that nobody went on with for long.
pub fn forget(host: &dyn Host, thread: &str) {
    kept::forget(host, Some(thread));
}

/// A tool of MCP in the words of the Responses API, in which [`Head`] has them.
fn function(tool: &Value) -> Value {
    json!({
        "type": "function",
        "name": tool["name"],
        "description": tool["description"],
        "strict": false,
        "parameters": tool["inputSchema"],
    })
}
