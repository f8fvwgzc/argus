//! One request to the Messages API, and its stream read to the end.
//!
//! The SDK is asynchronous and the agent is not: a request has a thread of its
//! own anyway, so the SDK gets a small runtime there. The body is the JSON of
//! `super::input`, not the SDK's own types, so that a history goes back with
//! the bytes it was stored with.

use crate::input::{Body, ToolCall};
use crate::llm::{Attempt, Event, Failure, Lost, Message, Reply, SILENCE};
use crate::review::ItemKind;
use crate::text::one_line;
use anthropic::error::ApiErrorKind;
use anthropic::types::beta::messages::{
    BetaContentBlock as Block, BetaContentBlockDelta as Delta, BetaMessage, BetaMessageParam, BetaMessageStreamEvent,
    BetaStopDetails, BetaStopReason as Stop, MessageCreateParams,
};
use anthropic::{CallError, StreamError};
use argus_providers::{anthropic_client, anthropic_error, Api, Secret, Tokens};
use serde_json::Value;
use std::sync::mpsc::Sender;

/// One request. Errors are without the key.
pub(crate) fn one_attempt(provider: &Api, body: &Body, send: &Sender<Message>) -> Attempt {
    match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(answer(provider, body, send)),
        Err(e) => Err(failed(format!("the request could not be prepared: {e}"))),
    }
}

fn failed(why: String) -> Lost {
    Lost::Failed(Failure::Other(why), Tokens::default())
}

async fn answer(provider: &Api, body: &Body, send: &Sender<Message>) -> Attempt {
    let client = anthropic_client(provider).map_err(|e| failed(format!("{e:#}")))?;
    // Only the betas of these parameters are sent: the body replaces the rest.
    let params = MessageCreateParams::new(body.model.as_str(), [], 0);
    let params = body.betas.iter().fold(params, |params, beta| params.add_beta(*beta));
    let mut stream = client
        .beta()
        .messages()
        .create_stream(params)
        .body("application/json", body.json.clone())
        // `crate::llm` tries again itself, the same way for both APIs.
        .max_retries(0)
        .timeout(SILENCE)
        .read_timeout(SILENCE)
        .accumulate()
        .await
        .map_err(|e| refused(provider, &body.model, &e))?;
    loop {
        let event = match stream.try_next().await {
            Ok(Some(event)) => event,
            Ok(None) => break,
            Err(e) => return Err(broken(&provider.key, &e, stream.message_so_far())),
        };
        let so_far = stream.message_so_far();
        let read = so_far.map(tokens_of).unwrap_or_default();
        let message = match so_far.and_then(|so_far| heard(&event, so_far)) {
            Some(event) => Message::Event(event),
            None => Message::Read(read),
        };
        send.send(message).map_err(|_| Lost::Failed(Failure::Stopped, read))?;
    }
    let message = stream.final_message().await;
    finished(message.map_err(|e| broken(&provider.key, &e, None))?)
}

/// An answer that is an error, or none at all.
fn refused(provider: &Api, model: &str, error: &CallError) -> Lost {
    let said = anthropic_error(&provider.key, error);
    let CallError::Api(e) = error else {
        return match error {
            CallError::Timeout(_) | CallError::Connection(_) => Lost::Retry(said, None, Tokens::default()),
            _ => failed(said),
        };
    };
    // These two have no code of their own, only their words.
    let words = said.to_lowercase();
    let too_long = e.kind() == ApiErrorKind::ContentTooLarge || words.contains("prompt is too long");
    if too_long {
        return Lost::Failed(Failure::TooLong(said), Tokens::default());
    }
    let what = match e.kind() {
        _ if words.contains("credit balance") => "the account has no credit left",
        ApiErrorKind::PaymentRequired => "the account has no credit left",
        ApiErrorKind::NotFound => &format!("the provider has no model {model} for this key"),
        ApiErrorKind::RateLimit => "the rate limit of the account is reached",
        ApiErrorKind::Overloaded => "the provider is overloaded",
        _ => "",
    };
    let why = if what.is_empty() {
        said
    } else {
        format!("{what}: {said}")
    };
    match e.is_retryable() {
        true => Lost::Retry(why, e.retry_after(), Tokens::default()),
        false => failed(why),
    }
}

/// The stream ended before the answer did.
fn broken(key: &Secret, error: &StreamError, so_far: Option<&BetaMessage>) -> Lost {
    // What was read is paid, also when it led to nothing.
    let tokens = so_far.map(tokens_of).unwrap_or_default();
    match error {
        StreamError::Event(e) => {
            let message = one_line(e.message().unwrap_or("no reason given"), 500);
            let why = format!("the provider failed: {}", key.redact(&message));
            match e.is_retryable() {
                true => Lost::Retry(why, e.retry_after(), tokens),
                false => Lost::Failed(Failure::Other(why), tokens),
            }
        }
        _ => Lost::Retry("the connection to the provider was lost".into(), None, tokens),
    }
}

/// A count of the API. What came from the cache, and what went into it, it
/// counts apart.
fn counted(new: Option<i64>, cached: Option<i64>, written: Option<i64>, output: Option<i64>) -> Tokens {
    let n = |count: Option<i64>| u64::try_from(count.unwrap_or(0)).unwrap_or(0);
    Tokens {
        input: n(new) + n(cached) + n(written),
        cached: n(cached),
        output: n(output),
        reasoning: 0,
    }
}

/// What the model that answered used.
fn own_tokens(message: &BetaMessage) -> Tokens {
    let usage = &message.usage;
    let thinking = usage.output_tokens_details.as_ref().map(|d| d.thinking_tokens);
    Tokens {
        reasoning: thinking.and_then(|n| u64::try_from(n).ok()).unwrap_or(0),
        ..counted(
            Some(usage.input_tokens),
            usage.cache_read_input_tokens,
            usage.cache_creation_input_tokens,
            Some(usage.output_tokens),
        )
    }
}

/// What the request used: also that of the models that declined before another
/// took over. They are listed in their order, the one that answered last.
fn tokens_of(message: &BetaMessage) -> Tokens {
    let mut all = own_tokens(message);
    let attempts = message.usage.iterations.as_deref().unwrap_or_default();
    for before in attempts.iter().rev().skip(1) {
        all.add(counted(
            before.input_tokens(),
            before.cache_read_input_tokens(),
            before.cache_creation_input_tokens(),
            before.output_tokens(),
        ));
    }
    all
}

/// The place of the text that block `at` is part of. A text right after
/// another goes on with it. So does the first text of a model that took over:
/// of what the one before it did, it is given only the texts.
fn place(content: &[Block], at: usize) -> u64 {
    let mut first = at;
    let mut taken_over = false;
    for (i, block) in content[..at].iter().enumerate().rev() {
        match block {
            Block::Text(_) => (first, taken_over) = (i, false),
            Block::Fallback(_) => taken_over = true,
            _ if taken_over => {}
            _ => break,
        }
    }
    first as u64
}

/// What one event of the stream lets the user hear.
fn heard(event: &BetaMessageStreamEvent, so_far: &BetaMessage) -> Option<Event> {
    let BetaMessageStreamEvent::ContentBlockDelta(event) = event else {
        return None;
    };
    let at = usize::try_from(event.index)
        .ok()
        .filter(|at| *at < so_far.content.len())?;
    match &event.delta {
        Delta::Text(delta) => Some(Event::Text(place(&so_far.content, at), delta.text.clone())),
        Delta::Thinking(delta) if !delta.thinking.is_empty() => {
            Some(Event::Reasoning(at as u64, delta.thinking.clone(), false))
        }
        _ => None,
    }
}

/// The texts and summaries of an answer, as they were heard.
fn said(content: &[Block]) -> Vec<(u64, ItemKind, String)> {
    let mut said: Vec<(u64, ItemKind, String)> = Vec::new();
    for (at, block) in content.iter().enumerate() {
        match block {
            Block::Text(block) => {
                let place = place(content, at);
                match said.iter_mut().find(|(p, ..)| *p == place) {
                    Some((.., text)) => text.push_str(&block.text),
                    None => said.push((place, ItemKind::Assistant, block.text.clone())),
                }
            }
            Block::Thinking(block) => said.push((at as u64, ItemKind::Reasoning, block.thinking.clone())),
            _ => {}
        }
    }
    said
}

/// What a whole answer means.
fn finished(message: BetaMessage) -> Attempt {
    let stop = message.stop_reason.clone().unwrap_or(Stop::EndTurn);
    let early = match &stop {
        Stop::Refusal => return Err(Lost::Failed(Failure::Other(declined(&message)), tokens_of(&message))),
        Stop::ModelContextWindowExceeded => {
            let why = "the conversation is larger than the model can read";
            return Err(Lost::Failed(Failure::TooLong(why.into()), tokens_of(&message)));
        }
        Stop::EndTurn | Stop::StopSequence | Stop::ToolUse | Stop::PauseTurn => None,
        Stop::MaxTokens => Some("the answer was cut, as it is longer than a model may write at once".to_string()),
        other => Some(format!("the provider ended the answer early ({})", other.as_str())),
    };
    let paused = stop == Stop::PauseTurn;
    // After any other end the last call may be half of one.
    let calls: Vec<ToolCall> = match stop {
        Stop::ToolUse => message
            .tool_uses()
            .map(|call| ToolCall {
                id: call.id.clone(),
                name: one_line(&call.name, 60),
                args: call
                    .parse_input()
                    .map_err(|e| format!("the arguments are not JSON: {e}")),
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok(Reply {
        said: said(&message.content),
        tokens: tokens_of(&message),
        size: own_tokens(&message).input,
        early,
        paused,
        other_model: other_model(&message),
        items: kept(message, !calls.is_empty() || paused).into_iter().collect(),
        calls,
    })
}

fn declined(message: &BetaMessage) -> String {
    let details = match &message.stop_details {
        Some(BetaStopDetails::Refusal(details)) => Some(details),
        _ => None,
    };
    let about = details
        .and_then(|d| d.category.as_ref())
        .map(|c| format!(" ({})", c.as_str()));
    let why = details
        .and_then(|d| d.explanation.as_deref())
        .map(|e| format!(": {}", one_line(e, 500)));
    format!(
        "{} declined to answer{}{}",
        message.model.as_str(),
        about.unwrap_or_default(),
        why.unwrap_or_default()
    )
}

/// The model that answered in place of one that declined. `message.model`
/// alone does not tell: it names the version behind a short name too.
fn other_model(message: &BetaMessage) -> Option<String> {
    let mut attempts = message.usage.iterations.iter().flatten();
    let took_over = attempts.any(|attempt| attempt.kind() == "fallback_message");
    took_over.then(|| message.model.as_str().to_string())
}

/// The answer as a message of the conversation. Every block stays as it came,
/// except those the API does not take back: empty text; the thinking and the
/// calls of a model that declined before another went on; and, unless the turn
/// goes on, what follows the last text: thinking that led to nothing, or half
/// a call.
fn kept(message: BetaMessage, goes_on: bool) -> Option<Value> {
    let mut message = serde_json::to_value(BetaMessageParam::from(message)).ok()?;
    let content = message["content"].as_array_mut()?;
    let takeover = content
        .iter()
        .rposition(|block| block["type"] == "fallback")
        .unwrap_or(0);
    let mut at = 0;
    content.retain(|block| {
        let before = at < takeover;
        at += 1;
        match block["type"].as_str() {
            Some("text") => block["text"].as_str().is_some_and(|text| !text.trim().is_empty()),
            Some("fallback") => true,
            _ => !before,
        }
    });
    if !goes_on {
        let last_text = content.iter().rposition(|block| block["type"] == "text");
        content.truncate(last_text.map_or(0, |at| at + 1));
    }
    (!content.is_empty()).then_some(message)
}
