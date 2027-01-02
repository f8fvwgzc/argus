//! One request to the Responses API, and its stream read to the end.

use super::input::{calls, text_of};
use crate::llm::{Attempt, Event, Failure, Lost, Message, Reply};
use crate::review::ItemKind;
use crate::text::one_line;
use argus_providers::{http_error, outbound, read_text, unreachable, Api, Secret, Tokens};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::Sender;
use std::time::Duration;

/// The largest event and error body read.
const MAX_LINE: u64 = 64 * 1024 * 1024;
const MAX_ERROR_BODY: u64 = 64 * 1024;

fn tokens_of(response: &Value) -> Tokens {
    let n = |path: &str| response.pointer(path).and_then(Value::as_u64).unwrap_or(0);
    Tokens {
        input: n("/usage/input_tokens"),
        cached: n("/usage/input_tokens_details/cached_tokens"),
        output: n("/usage/output_tokens"),
        reasoning: n("/usage/output_tokens_details/reasoning_tokens"),
    }
}

/// A failure that another try cannot repair, by the error's code and parameter.
fn final_failure(error: &Value, message: &str) -> Failure {
    let field = |name: &str| error.get(name).and_then(Value::as_str).unwrap_or("");
    if field("code") == "context_length_exceeded" {
        Failure::TooLong(message.to_string())
    } else if field("param") == "reasoning.summary" {
        Failure::NoSummary(message.to_string())
    } else {
        Failure::Other(message.to_string())
    }
}

/// `try again in 1.5s` or `… 20ms` in the text of a rate limit (from Codex's client).
fn wait_in_words(message: &str) -> Option<Duration> {
    let lower = message.to_ascii_lowercase();
    let rest = lower.split_once("try again in")?.1.trim_start();
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let amount: f64 = rest[..end].parse().ok()?;
    let seconds = if rest[end..].trim_start().starts_with("ms") {
        amount / 1000.0
    } else if rest[end..].trim_start().starts_with('s') {
        amount
    } else {
        return None;
    };
    Duration::try_from_secs_f64(seconds).ok()
}

/// One request. Errors are without the key.
pub(crate) fn one_attempt(agent: &outbound::Client, provider: &Api, body: &str, send: &Sender<Message>) -> Attempt {
    let url = format!("{}/responses", provider.base_url);
    let mut ask = agent.to(&url).post(&url);
    if provider.window.is_some() {
        // This daemon adds nothing to what its own agent says.
        ask = ask.header("X-Argus-Agent", "1");
    }
    let sent = ask
        .header("Authorization", provider.key.bearer())
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .header("Accept-Encoding", "identity")
        .send(body);
    let response = match sent {
        Ok(response) => response,
        Err(e) => {
            let why = unreachable(&provider.key, &e);
            return Err(Lost::Retry(why, None, Tokens::default()));
        }
    };
    let status = response.status().as_u16();
    if status != 200 {
        // Seconds; the form with a date is not used by these providers.
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let body = read_text(response.into_body().into_reader(), MAX_ERROR_BODY);
        let why = provider.key.redact(&http_error(status, &body));
        let error = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v.get("error").cloned())
            .unwrap_or(Value::Null);
        // No money left is also a 429, and no wait helps against it.
        let spent = is_spent(&error);
        return if (status == 429 && !spent) || status >= 500 {
            Err(Lost::Retry(
                why,
                wait.or_else(|| wait_in_words(&body)),
                Tokens::default(),
            ))
        } else {
            Err(Lost::Failed(final_failure(&error, &why), Tokens::default()))
        };
    }
    read_stream(BufReader::new(response.into_body().into_reader()), &provider.key, send)
}

fn is_spent(error: &Value) -> bool {
    matches!(
        error.get("code").and_then(Value::as_str),
        Some(
            "insufficient_quota"
                | "credit_balance_exhausted"
                | "organization_spend_limit_exceeded"
                | "project_spend_limit_exceeded"
        )
    )
}

/// Read server-sent events until the answer is complete.
fn read_stream(mut reader: impl BufRead, key: &Secret, send: &Sender<Message>) -> Attempt {
    let mut items = Vec::new();
    let mut data = String::new();
    loop {
        let mut line = Vec::new();
        let read = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line);
        let ended = !matches!(read, Ok(n) if n > 0);
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches(['\n', '\r']);
        if let Some(more) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(more.strip_prefix(' ').unwrap_or(more));
        }
        // An empty line ends an event.
        if (line.is_empty() || ended) && !data.is_empty() {
            let event: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
            data.clear();
            let message = match take_event(&event, &mut items, key) {
                // This API says what a request used only at its end.
                Taken::Nothing => Message::Read(Tokens::default()),
                Taken::Heard(event) => Message::Event(event),
                Taken::End(attempt) => return attempt,
            };
            if send.send(message).is_err() {
                return Err(Lost::Failed(Failure::Stopped, Tokens::default()));
            }
        }
        if ended {
            return Err(Lost::Retry(
                "the connection to the provider was lost".into(),
                None,
                Tokens::default(),
            ));
        }
    }
}

enum Taken {
    Nothing,
    Heard(Event),
    End(Attempt),
}

/// An output item and its place in the answer.
type Placed = (u64, Value);

/// The finished answer. `early` says why the provider ended it, if it did.
fn reply_of(mut items: Vec<Placed>, tokens: Tokens, early: Option<String>) -> Reply {
    let said = items.iter().filter_map(|(place, item)| {
        let kind = match item["type"].as_str()? {
            "message" => ItemKind::Assistant,
            "reasoning" => ItemKind::Reasoning,
            _ => return None,
        };
        Some((*place, kind, text_of(item)))
    });
    let said = said.collect();
    // Reasoning that led to nothing is refused when it is sent back.
    while items.last().is_some_and(|(_, item)| item["type"] == "reasoning") {
        items.pop();
    }
    Reply {
        said,
        calls: calls(items.iter().map(|(_, item)| item)),
        items: items.into_iter().map(|(_, item)| item).collect(),
        size: tokens.input,
        tokens,
        early,
        ..Reply::default()
    }
}

/// What one event of the stream means.
fn take_event(event: &Value, items: &mut Vec<Placed>, key: &Secret) -> Taken {
    let place = event.get("output_index").and_then(Value::as_u64).unwrap_or(0);
    let delta = || event.get("delta").and_then(Value::as_str).unwrap_or("").to_string();
    match event.get("type").and_then(Value::as_str).unwrap_or("") {
        "response.output_text.delta" | "response.refusal.delta" => Taken::Heard(Event::Text(place, delta())),
        "response.reasoning_summary_part.added" => {
            let later = event.get("summary_index").and_then(Value::as_u64).unwrap_or(0) > 0;
            Taken::Heard(Event::Reasoning(place, String::new(), later))
        }
        "response.reasoning_summary_text.delta" => Taken::Heard(Event::Reasoning(place, delta(), false)),
        "response.output_item.done" => {
            if let Some(item) = event.get("item") {
                items.push((place, item.clone()));
            }
            Taken::Nothing
        }
        kind @ ("response.completed" | "response.incomplete") => {
            let response = event.get("response").unwrap_or(&Value::Null);
            let mut early = None;
            if kind == "response.incomplete" {
                let reason = response.pointer("/incomplete_details/reason").and_then(Value::as_str);
                let reason = reason.unwrap_or("unknown");
                if reason == "content_filter" {
                    let why = "the provider's content filter ended the answer".to_string();
                    return Taken::End(Err(Lost::Failed(Failure::Other(why), tokens_of(response))));
                }
                early = Some(format!("the provider ended the answer early ({reason})"));
            }
            let reply = reply_of(std::mem::take(items), tokens_of(response), early);
            Taken::End(Ok(reply))
        }
        "response.failed" | "error" => {
            let response = event.get("response").unwrap_or(&Value::Null);
            let error = response
                .get("error")
                .or_else(|| event.get("error"))
                .filter(|e| !e.is_null())
                .unwrap_or(event);
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("no reason given");
            let why = format!("the provider failed: {}", key.redact(&one_line(message, 500)));
            let code = error.get("code").and_then(Value::as_str).unwrap_or("");
            let final_code = is_spent(error)
                || matches!(
                    code,
                    "context_length_exceeded"
                        | "invalid_prompt"
                        | "usage_not_included"
                        | "cyber_policy"
                        | "bio_policy"
                        | "misalignment_policy_violation"
                );
            Taken::End(if final_code {
                Err(Lost::Failed(final_failure(error, &why), tokens_of(response)))
            } else {
                Err(Lost::Retry(why, wait_in_words(message), tokens_of(response)))
            })
        }
        _ => Taken::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn read(stream: &str) -> (Attempt, Vec<Event>) {
        let (send, receive) = mpsc::channel();
        let key = Secret::parse("sk-test-0123456789").unwrap();
        let end = read_stream(stream.as_bytes(), &key, &send);
        drop(send);
        let events = receive
            .into_iter()
            .filter_map(|m| match m {
                Message::Event(e) => Some(e),
                Message::Read(_) | Message::End(_) => None,
            })
            .collect();
        (end, events)
    }

    #[test]
    fn an_answer_with_text_reasoning_and_usage() {
        let stream = "event: response.created\r\ndata: {\"type\":\"response.created\"}\r\n\r\n\
            data: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":0,\"delta\":\"Hm\"}\n\n\
            data: {\"type\":\"response.output_text.delta\",\"output_index\":1,\ndata: \"delta\":\"Hi\"}\n\n\
            data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"message\",\"id\":\"m1\"}}\n\n\
            data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"input_tokens_details\":{\"cached_tokens\":4},\"output_tokens\":3,\"output_tokens_details\":{\"reasoning_tokens\":2}}}}\n\n";
        let (end, events) = read(stream);
        let Ok(reply) = end else { panic!("not done") };
        assert_eq!(
            reply.tokens,
            Tokens {
                input: 10,
                cached: 4,
                output: 3,
                reasoning: 2
            }
        );
        assert_eq!(reply.items, [serde_json::json!({ "type": "message", "id": "m1" })]);
        assert_eq!(
            events,
            vec![Event::Reasoning(0, "Hm".into(), false), Event::Text(1, "Hi".into())]
        );
    }

    #[test]
    fn a_provider_that_is_not_there_is_said_in_plain_words() {
        let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let provider = Api {
            base_url: format!("http://{}", nobody.local_addr().unwrap()),
            key: Secret::parse("sk-test-0123456789").unwrap(),
            window: None,
        };
        drop(nobody);
        let (send, _receive) = mpsc::channel();
        let end = one_attempt(&outbound::client(|c| c), &provider, "{}", &send);
        let Err(Lost::Retry(why, None, _)) = end else {
            panic!("another try is worth it")
        };
        assert_eq!(
            why,
            "the provider cannot be reached: nothing answers at its address. Check the address, or try again later"
        );
    }

    #[test]
    fn streams_that_fail() {
        let (end, _) = read("data: {\"type\":\"response.created\"}\n\n");
        assert!(matches!(end, Err(Lost::Retry(why, None, _)) if why.contains("lost")));
        let (end, _) = read("data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"Please try again in 1.5s.\"}}}\n\n");
        assert!(matches!(end, Err(Lost::Retry(_, Some(wait), _)) if wait == Duration::from_millis(1500)));
        let (end, _) = read("data: {\"type\":\"error\",\"error\":{\"code\":\"insufficient_quota\",\"message\":\"No money for sk-test-0123456789\"}}\n\n");
        assert!(
            matches!(end, Err(Lost::Failed(Failure::Other(why), _)) if why == "the provider failed: No money for ***")
        );
        let (end, _) = read("data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"too long\"}}}\n\n");
        assert!(matches!(end, Err(Lost::Failed(Failure::TooLong(_), _))));
        let (end, _) = read("data: {\"type\":\"response.incomplete\",\"response\":{\"incomplete_details\":{\"reason\":\"max_output_tokens\"}}}\n\n");
        assert!(
            matches!(end, Ok(reply) if reply.early.as_deref().is_some_and(|why| why.contains("max_output_tokens")))
        );
    }

    #[test]
    fn an_answer_nobody_waits_for_is_read_no_further() {
        // Only a call is written: there is nothing to hear.
        let stream = "data: {\"type\":\"response.function_call_arguments.delta\",\"delta\":\"{\"}\n\n\
            data: {\"type\":\"response.completed\",\"response\":{}}\n\n";
        assert!(read(stream).0.is_ok());
        let (send, receive) = mpsc::channel();
        drop(receive);
        let key = Secret::parse("sk-test-0123456789").unwrap();
        let end = read_stream(stream.as_bytes(), &key, &send);
        assert!(matches!(end, Err(Lost::Failed(Failure::Stopped, _))));
    }

    #[test]
    fn an_answer_the_filter_ended_has_its_price() {
        let (end, _) = read("data: {\"type\":\"response.incomplete\",\"response\":{\"incomplete_details\":{\"reason\":\"content_filter\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":3}}}\n\n");
        assert!(matches!(end, Err(Lost::Failed(Failure::Other(_), tokens)) if tokens.total() == 13));
    }

    #[test]
    fn waits_in_words() {
        assert_eq!(wait_in_words("Try again in 20ms."), Some(Duration::from_millis(20)));
        assert_eq!(wait_in_words("try again in 2 seconds"), Some(Duration::from_secs(2)));
        assert_eq!(wait_in_words("try again in a while"), None);
        assert_eq!(wait_in_words("no"), None);
    }
}
