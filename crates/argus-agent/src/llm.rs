//! Asking a model: one streamed request at a time, and its retries, the same
//! for both APIs. A request runs on its own thread, so that stopping a review
//! never waits for the network.

use crate::input::{Body, Form, ToolCall};
use crate::process::Cancel;
use crate::review::ItemKind;
use crate::{claude, openai};
use argus_providers::{Api, Tokens};
use serde_json::Value;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often a request is sent again before its error is final.
const MAX_RETRIES: u32 = 5;
const FIRST_PAUSE: Duration = Duration::from_millis(500);
/// A provider that asks for a longer wait than this gets no second request.
const LONGEST_WAIT: Duration = Duration::from_secs(120);
/// A stream that is silent for this long is lost (Codex's own limit).
pub(crate) const SILENCE: Duration = Duration::from_secs(300);
const TICK: Duration = Duration::from_millis(50);

/// What is heard while an answer is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// More text of the answer's item number `0`.
    Text(u64, String),
    /// More of its reasoning summary; a new paragraph when the flag is set.
    Reasoning(u64, String, bool),
    /// The request failed on its way and is sent again: what was heard is void.
    Again,
}

/// A finished answer.
#[derive(Debug, Clone, Default)]
pub(crate) struct Reply {
    /// What goes back into the conversation, exactly as it came.
    pub items: Vec<Value>,
    /// Its texts and summaries with their places, as they were heard.
    pub said: Vec<(u64, ItemKind, String)>,
    pub calls: Vec<ToolCall>,
    /// Tokens of this request, failed attempts included.
    pub tokens: Tokens,
    /// Input tokens of the model that answered: the size of the conversation.
    pub size: u64,
    /// Why the answer ended before the model was done, as a sentence.
    pub early: Option<String>,
    /// The provider takes a pause in a long turn: ask again to go on.
    pub paused: bool,
    /// The model that answered, when it is not the one that was asked.
    pub other_model: Option<String>,
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    Stopped,
    /// The conversation is larger than the model can read.
    TooLong(String),
    /// The provider gives this account no reasoning summaries.
    NoSummary(String),
    /// A sentence for the user, without the key.
    Other(String),
}

/// A request without an answer, and what it used all the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unanswered {
    pub why: Failure,
    pub tokens: Tokens,
}

/// How one attempt ended.
pub(crate) type Attempt = Result<Reply, Lost>;

/// An attempt that gave no answer.
pub(crate) enum Lost {
    /// Worth another try, after the wait the provider asked for.
    Retry(String, Option<Duration>, Tokens),
    Failed(Failure, Tokens),
}

/// What the thread of an attempt sends: something for every event of the
/// stream, as a message nobody takes tells it that the answer is not wanted
/// any more.
pub(crate) enum Message {
    Event(Event),
    /// An event with nothing to hear, and what the attempt used so far, as far
    /// as the provider has said.
    Read(Tokens),
    End(Attempt),
}

pub(crate) struct Client {
    agent: ureq::Agent,
}

impl Client {
    pub(crate) fn new() -> Client {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // The key must not follow a redirect to another address.
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_per_read(Some(SILENCE))
            .build();
        Client {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    /// Send `body` and hear the answer. Returns at once when `cancel` is set,
    /// also in the middle of an answer.
    pub(crate) fn respond(
        &self,
        provider: &Api,
        body: Body,
        cancel: &Cancel,
        hear: &mut dyn FnMut(Event),
    ) -> Result<Reply, Unanswered> {
        let body = Arc::new(body);
        let mut spent = Tokens::default();
        let mut attempt = 0;
        loop {
            let (send, receive) = mpsc::channel();
            let (agent, provider, body) = (self.agent.clone(), provider.clone(), body.clone());
            std::thread::spawn(move || {
                let end = match body.form {
                    Form::Responses => openai::stream::one_attempt(&agent, &provider, &body.json, &send),
                    Form::Messages => claude::stream::one_attempt(&provider, &body, &send),
                };
                let _ = send.send(Message::End(end));
            });
            let mut read = Tokens::default();
            let end = loop {
                if cancel.is_set() {
                    // Nobody listens any more: the thread ends at the next
                    // event of the stream and closes the connection.
                    break Err(Lost::Failed(Failure::Stopped, read));
                }
                match receive.recv_timeout(TICK) {
                    Ok(Message::Event(event)) => hear(event),
                    Ok(Message::Read(tokens)) => read = tokens,
                    Ok(Message::End(end)) => break end,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        let why = Failure::Other("the request could not be sent".into());
                        break Err(Lost::Failed(why, read));
                    }
                }
            };
            let (why, wait) = match end {
                Ok(mut reply) => {
                    reply.tokens.add(spent);
                    return Ok(reply);
                }
                Err(Lost::Failed(why, tokens)) => {
                    spent.add(tokens);
                    return Err(Unanswered { why, tokens: spent });
                }
                Err(Lost::Retry(why, wait, tokens)) => {
                    spent.add(tokens);
                    (why, wait)
                }
            };
            let wait = wait.unwrap_or(FIRST_PAUSE * 2u32.pow(attempt.min(6)));
            let given_up = |why: Failure| Err(Unanswered { why, tokens: spent });
            if attempt >= MAX_RETRIES {
                return given_up(Failure::Other(format!("{why} (after {} tries)", attempt + 1)));
            }
            if wait > LONGEST_WAIT {
                return given_up(Failure::Other(format!(
                    "{why} (the provider asks to wait {} seconds)",
                    wait.as_secs()
                )));
            }
            hear(Event::Again);
            let until = Instant::now() + wait;
            while Instant::now() < until {
                if cancel.is_set() {
                    return given_up(Failure::Stopped);
                }
                std::thread::sleep(TICK.min(until.saturating_duration_since(Instant::now())));
            }
            attempt += 1;
        }
    }
}
