//! The answer of a chat server, as the events of OpenAI's Responses API that Codex reads.

use crate::ask::{called, Asked, SUMMARY};
use crate::words;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// What an answer used, as far as the server said it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Used {
    pub input: u64,
    /// `None`: the server does not say it.
    pub cached: Option<u64>,
    pub output: u64,
    pub thought: u64,
}

#[derive(Default)]
struct Call {
    /// Its number among the calls of an answer, and the name that the server gave it.
    at: u64,
    id: String,
    name: String,
    arguments: String,
}

/// The bytes from which on words before the call of a tool are a summary.
const A_SUMMARY: usize = 400;
/// Some servers put what a model thinks into its text, between these marks.
const THINKS: (&str, &str) = ("<think>", "</think>");

pub(crate) struct Telling<'a> {
    asked: &'a Asked,
    model: &'a str,
    id: String,
    created: u64,
    message: String,
    /// What the person has read of the answer.
    text: String,
    /// Text that may still turn out to be a mark.
    held: String,
    thinking: bool,
    /// Bytes of what the model thought.
    thought: u64,
    calls: Vec<Call>,
    finish: Option<String>,
    pub used: Option<Used>,
    done: Vec<Value>,
    /// The model was asked once more, because it had said that it can do nothing.
    asked_again: bool,
}

/// A number that no other item of any conversation has.
fn fresh(kind: &str) -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!(
        "{kind}_{:016x}{:08x}{count:08x}",
        now.as_nanos() as u64,
        std::process::id()
    )
}

impl<'a> Telling<'a> {
    pub(crate) fn new(asked: &'a Asked, model: &'a str) -> Telling<'a> {
        Telling {
            asked,
            model,
            id: fresh("resp"),
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            message: fresh("msg"),
            text: String::new(),
            held: String::new(),
            thinking: false,
            thought: 0,
            calls: Vec::new(),
            finish: None,
            used: None,
            done: Vec::new(),
            asked_again: false,
        }
    }

    /// The answer as it is now.
    fn response(&self, status: &str) -> Value {
        let mut response = json!({
            "id": self.id,
            "object": "response",
            "created_at": self.created,
            "status": status,
            "model": self.model,
            "output": self.done,
        });
        if let Some(used) = self.used {
            response["usage"] = json!({
                "input_tokens": used.input,
                "input_tokens_details": { "cached_tokens": used.cached.unwrap_or(0) },
                "output_tokens": used.output,
                "output_tokens_details": { "reasoning_tokens": used.thought },
                // By this one Codex decides when it compacts.
                "total_tokens": (used.input + used.output).min(self.asked.told_at_most),
            });
        }
        response
    }

    fn event(&self, kind: &str, more: Value) -> Vec<u8> {
        // Who wants it in one piece gets it at the end.
        if !self.asked.stream {
            return Vec::new();
        }
        let mut event = json!({ "type": kind });
        if let (Some(event), Value::Object(more)) = (event.as_object_mut(), more) {
            event.extend(more);
        }
        format!("event: {kind}\ndata: {event}\n\n").into_bytes()
    }

    pub(crate) fn begin(&self) -> Vec<u8> {
        self.event("response.created", json!({ "response": self.response("in_progress") }))
    }

    /// A word in between, so that Codex does not take a model that reads for a broken line.
    pub(crate) fn still(&self) -> Vec<u8> {
        self.event(
            "response.in_progress",
            json!({ "response": { "id": self.id, "status": "in_progress" } }),
        )
    }

    /// The model has said something: its answer cannot begin again.
    pub(crate) fn has_begun(&self) -> bool {
        !self.text.is_empty() || !self.calls.is_empty() || self.thought > 0
    }

    /// What the model wrote, without the call of a tool behind it: one that the server could not
    /// read comes as text.
    fn summary(&self) -> &str {
        self.text.split("<tool_call>").next().unwrap_or_default().trim()
    }

    /// A summary was wanted, and the model wrote none. A few words before the call of a tool are
    /// none either: it went on with the work.
    pub(crate) fn lacks_summary(&self) -> bool {
        let words = self.summary().len();
        let calls = !self.calls.is_empty() || words < self.text.trim().len();
        self.asked.summary && words < if calls { A_SUMMARY } else { 1 }
    }

    /// The model has tools, and can read or write with them: what it writes may be a call.
    fn has_tools(&self) -> bool {
        !self.asked.tools.is_empty() && !self.asked.summary && !self.asked.json
    }

    /// The model called nothing and says that it cannot do a thing that it can, and nobody has read
    /// it yet. Given once: what it says the second time is its answer.
    pub(crate) fn forgot_its_tools(&mut self) -> Option<words::Cannot> {
        let forgot = self.has_tools()
            && !self.asked_again
            && self.looks()
            && self.calls.is_empty()
            && self.text.is_empty()
            && !self.thinking
            && words::forgot(&self.held).is_some();
        self.asked_again |= forgot;
        forgot.then(|| words::forgot(&self.held)).flatten()
    }

    /// It can look into a folder: with a tool of Codex or of Argus's own agent.
    fn looks(&self) -> bool {
        let looks = |name: &str| name == "exec_command" || name == "read_file";
        self.asked.tools.iter().any(|tool| looks(&tool.called))
    }

    /// The model is asked again: what it said is forgotten. Nobody has read any of it.
    pub(crate) fn again(&mut self) {
        (self.text, self.held) = Default::default();
        (self.thinking, self.thought) = (false, 0);
        self.calls.clear();
        self.finish = None;
    }

    /// The next piece that the server sent.
    pub(crate) fn hear(&mut self, piece: &Value) -> Vec<u8> {
        let number = |value: &Value| value.as_u64().unwrap_or(0);
        if let Some(usage) = piece["usage"].as_object().map(|_| &piece["usage"]) {
            self.used = Some(Used {
                input: number(&usage["prompt_tokens"]),
                cached: usage["prompt_tokens_details"]["cached_tokens"].as_u64(),
                output: number(&usage["completion_tokens"]),
                thought: number(&usage["completion_tokens_details"]["reasoning_tokens"]),
            });
        }
        let choice = &piece["choices"][0];
        if let Some(why) = choice["finish_reason"].as_str() {
            self.finish = Some(why.to_string());
        }
        // A server that does not stream sends the whole message.
        let delta = if choice["delta"].is_object() {
            &choice["delta"]
        } else {
            &choice["message"]
        };
        for key in ["reasoning_content", "reasoning"] {
            self.thought += delta[key].as_str().map_or(0, |text| text.len() as u64);
        }
        for (at, call) in delta["tool_calls"].as_array().into_iter().flatten().enumerate() {
            let at = call["index"].as_u64().unwrap_or(at as u64);
            let word = |value: &Value| value.as_str().unwrap_or_default().to_string();
            let (id, name) = (word(&call["id"]), word(&call["function"]["name"]));
            // Some servers give every call the same number. Then only its id says that it is another.
            let other = |known: &Call| !name.is_empty() && !id.is_empty() && !known.id.is_empty() && known.id != id;
            let place = self.calls.iter().rposition(|known| known.at == at);
            let place = place.filter(|place| !other(&self.calls[*place])).unwrap_or_else(|| {
                self.calls.push(Call { at, ..Call::default() });
                self.calls.len() - 1
            });
            let known = &mut self.calls[place];
            if known.id.is_empty() {
                known.id = id;
            }
            if known.name.is_empty() {
                known.name = name;
            }
            match &call["function"]["arguments"] {
                Value::String(more) => known.arguments.push_str(more),
                // Some give the object itself.
                whole @ Value::Object(_) => known.arguments = whole.to_string(),
                _ => {}
            }
        }
        match delta["content"].as_str() {
            Some(more) if !more.is_empty() => {
                self.held.push_str(more);
                let text = self.open_text(false);
                self.say(&text)
            }
            _ => Vec::new(),
        }
    }

    /// What of the held text is for the person: not what the model thinks, and not a piece that
    /// may become a mark. At the `end` nothing is held any longer.
    fn open_text(&mut self, end: bool) -> String {
        loop {
            let (mark, at) = match self.thinking {
                true => (THINKS.1, self.held.find(THINKS.1)),
                // Only the beginning of an answer is thinking: later it is an answer about marks.
                false if self.text.is_empty() => {
                    let begins = self.held.trim_start();
                    (
                        THINKS.0,
                        begins.starts_with(THINKS.0).then(|| self.held.len() - begins.len()),
                    )
                }
                false => return self.without_calls(end),
            };
            if let Some(at) = at {
                self.thought += if self.thinking { at as u64 } else { 0 };
                self.held.drain(..at + mark.len());
                self.thinking = !self.thinking;
                continue;
            }
            if self.thinking {
                let keep = if end { 0 } else { half_mark(&self.held, mark) };
                let gone = self.held.len() - keep;
                self.thought += gone as u64;
                self.held.drain(..gone);
                return String::new();
            }
            let begins = self.held.trim_start();
            let waits = !end && mark.starts_with(begins);
            return if waits { String::new() } else { self.without_calls(end) };
        }
    }

    /// The held text that is no call of a tool and will not become one. Of an answer that begins as
    /// if the model had no tools, nothing is given before its end.
    fn without_calls(&mut self, end: bool) -> String {
        if end || !self.has_tools() {
            return std::mem::take(&mut self.held);
        }
        if self.text.is_empty() && (words::too_short(&self.held) || words::forgot(&self.held).is_some()) {
            return String::new();
        }
        let starts = self.text.is_empty() || self.text.ends_with('\n');
        let to = words::may_call(&self.held, starts).unwrap_or(self.held.len());
        self.held.drain(..to).collect()
    }

    /// The calls that the model wrote as text at the end of its answer become calls.
    fn calls_in(&mut self, text: &mut String) {
        if !self.has_tools() || !self.calls.is_empty() {
            return;
        }
        let starts = self.text.is_empty() || self.text.ends_with('\n');
        if let Some((from, found)) = words::calls(text, starts, &self.asked.tools) {
            text.truncate(from);
            let call = |(at, (name, arguments))| Call {
                at: at as u64,
                id: String::new(),
                name,
                arguments,
            };
            self.calls = found.into_iter().enumerate().map(call).collect();
        }
    }

    fn say(&mut self, text: &str) -> Vec<u8> {
        let first = self.text.is_empty();
        let text = if first { text.trim_start() } else { text };
        if text.is_empty() {
            return Vec::new();
        }
        self.text.push_str(text);
        // A summary is for the model, and JSON is only right as a whole.
        if self.asked.summary || self.asked.json {
            return Vec::new();
        }
        let mut out = Vec::new();
        if first {
            let item = json!({ "id": self.message, "type": "message", "role": "assistant", "status": "in_progress", "content": [] });
            out = self.event("response.output_item.added", json!({ "output_index": 0, "item": item }));
        }
        let more = json!({ "item_id": self.message, "output_index": 0, "content_index": 0, "delta": text });
        out.extend(self.event("response.output_text.delta", more));
        out
    }

    /// The server has said all: the answer is closed.
    pub(crate) fn end(&mut self) -> Vec<u8> {
        let mut rest = self.open_text(true);
        self.calls_in(&mut rest);
        let mut out = self.say(&rest);
        let cut = self.finish.as_deref() == Some("length");
        let calls = std::mem::take(&mut self.calls);
        let calls: Vec<Call> = calls.into_iter().filter(|call| !call.name.is_empty()).collect();
        // A call that was cut off is none: its arguments have no end.
        let whole = |call: &Call| !cut || serde_json::from_str::<Value>(&call.arguments).is_ok();
        let (calls, broken): (Vec<Call>, Vec<Call>) = calls.into_iter().partition(whole);
        if self.asked.summary {
            let summary = format!("{SUMMARY}{}", self.summary());
            let item = json!({ "id": fresh("cmp"), "type": "compaction", "encrypted_content": summary });
            out.extend(self.item(item));
            return self.close(out);
        }
        if self.asked.json {
            self.text = without_fence(&self.text).to_string();
        } else if let Some(note) = self.note(cut, calls.is_empty(), !broken.is_empty()) {
            let gap = if self.text.is_empty() { "" } else { "\n\n" };
            out.extend(self.say(&format!("{gap}{note}")));
        }
        if !self.text.is_empty() {
            let content = json!([{ "type": "output_text", "text": self.text.trim_end(), "annotations": [] }]);
            let item = json!({ "id": self.message, "type": "message", "role": "assistant", "status": "completed", "content": content });
            out.extend(self.item(item));
        }
        for call in calls {
            let item = self.call(call);
            out.extend(self.item(item));
        }
        self.close(out)
    }

    /// What the person has to know of an answer that is not whole.
    fn note(&self, cut: bool, no_calls: bool, broken: bool) -> Option<String> {
        let most = self.asked.body["max_tokens"].as_u64().unwrap_or(0);
        let longer = "Settings, AI providers sets how long an answer of this model can be.";
        match (cut, self.text.is_empty()) {
            (true, true) if no_calls && !broken => Some(format!(
                "[The model thought until its answer had {most} tokens, and wrote nothing. Try it with less thinking. \
                 {longer}]"
            )),
            (true, _) => Some(format!("[The answer ends here because it had {most} tokens. {longer}]")),
            (false, true) if no_calls => Some("[The model gave an empty answer.]".to_string()),
            (false, false) if no_calls && self.asked_again => words::forgot(&self.text).map(|cannot| {
                let but = match cannot {
                    words::Cannot::Look => {
                        "It has tools to look into your folder and was asked twice, but it called none."
                    }
                    words::Cannot::Code => "It was told that it can write code, and was asked twice.",
                };
                format!(
                    "[This answer is from {}. {but} Another model may do this better.]",
                    self.model
                )
            }),
            _ => None,
        }
    }

    fn call(&self, call: Call) -> Value {
        let id = fresh("call");
        let Some(tool) = self.asked.tools.iter().find(|tool| tool.called == call.name) else {
            // Codex says that there is no such tool, and keeps the call. OpenAI takes no
            // conversation with a name that has other signs.
            let name = called(None, &call.name);
            return json!({ "id": fresh("fc"), "type": "function_call", "status": "completed", "call_id": id, "name": name, "arguments": arguments(&call.arguments) });
        };
        if tool.plain {
            let input = match serde_json::from_str::<Value>(&call.arguments) {
                Ok(Value::Object(own)) => match own.get("input").or_else(|| own.values().next()) {
                    Some(Value::String(text)) => text.clone(),
                    _ => call.arguments.clone(),
                },
                Ok(Value::String(text)) => text,
                _ => call.arguments.clone(),
            };
            let input = if tool.name == "apply_patch" {
                framed(&input)
            } else {
                input
            };
            return json!({ "id": fresh("ctc"), "type": "custom_tool_call", "status": "completed", "call_id": id, "name": tool.name, "input": input });
        }
        let mut item = json!({ "id": fresh("fc"), "type": "function_call", "status": "completed", "call_id": id, "name": tool.name, "arguments": arguments(&call.arguments) });
        if let Some(group) = &tool.group {
            item["namespace"] = json!(group);
        }
        item
    }

    fn item(&mut self, item: Value) -> Vec<u8> {
        let event = self.event(
            "response.output_item.done",
            json!({ "output_index": self.done.len(), "item": item }),
        );
        self.done.push(item);
        event
    }

    fn close(&mut self, mut out: Vec<u8>) -> Vec<u8> {
        if let Some(used) = self.used.as_mut().filter(|used| used.thought == 0 && self.thought > 0) {
            // The server counts only the whole: its part by length.
            let whole = self.thought + self.text.len() as u64;
            used.thought = (used.output * self.thought).checked_div(whole).unwrap_or(0);
        }
        // Codex counts a conversation by what is said here.
        self.used.get_or_insert_default();
        let response = self.response("completed");
        out.extend(self.event("response.completed", json!({ "response": response })));
        if !self.asked.stream {
            out = response.to_string().into_bytes();
        }
        out
    }

    /// The answer cannot go on. Codex shows `message`, and does not ask again.
    pub(crate) fn failed(&mut self, why: &Why) -> Vec<u8> {
        let error = why.to_json();
        let mut response = self.response("failed");
        response["error"] = error.clone();
        match self.asked.stream {
            true => self.event("response.failed", json!({ "response": response })),
            false => json!({ "error": error }).to_string().into_bytes(),
        }
    }
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Why {
    /// The conversation does not fit into the window.
    TooLong(String),
    Other(String),
}

impl Why {
    pub(crate) fn text(&self) -> &str {
        match self {
            Why::TooLong(text) | Why::Other(text) => text,
        }
    }

    /// In the words that Codex knows: with the first it makes the conversation shorter, and with
    /// the second it shows the message at once.
    pub(crate) fn to_json(&self) -> Value {
        let code = match self {
            Why::TooLong(_) => "context_length_exceeded",
            Why::Other(_) => "invalid_prompt",
        };
        json!({ "type": "invalid_request_error", "code": code, "message": self.text() })
    }
}

/// Bytes at the end of `text` with which `mark` could begin.
fn half_mark(text: &str, mark: &str) -> usize {
    (1..mark.len()).rev().find(|n| text.ends_with(&mark[..*n])).unwrap_or(0)
}

/// A call without arguments has none for some servers, and an object for Codex.
fn arguments(text: &str) -> &str {
    if text.trim().is_empty() {
        "{}"
    } else {
        text
    }
}

/// `text` without the ``` that many models put around JSON and patches.
fn without_fence(text: &str) -> &str {
    let text = text.trim();
    let Some(inner) = text.strip_prefix("```").and_then(|rest| rest.strip_suffix("```")) else {
        return text;
    };
    // The language stands behind the first ```.
    inner
        .trim_start_matches(|c: char| c.is_ascii_alphabetic())
        .trim_matches(['\n', '\r', ' '])
}

/// A patch with its first and last line, which small models leave away.
fn framed(patch: &str) -> String {
    const BEGIN: &str = "*** Begin Patch";
    const END: &str = "*** End Patch";
    let patch = without_fence(patch).trim_matches('\n');
    let begins = ["*** Update File:", "*** Add File:", "*** Delete File:"];
    let bare = begins.iter().any(|line| patch.starts_with(line));
    if !bare && !patch.starts_with(BEGIN) {
        return patch.to_string();
    }
    let head = if bare { format!("{BEGIN}\n") } else { String::new() };
    let tail = if patch.trim_end().ends_with(END) {
        ""
    } else {
        "\n*** End Patch"
    };
    format!("{head}{patch}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::Tool;

    fn asked() -> Asked {
        let tool = |called: &str, group: Option<&str>, name: &str, plain: bool| Tool {
            called: called.into(),
            group: group.map(String::from),
            name: name.into(),
            plain,
        };
        Asked {
            body: json!({ "max_tokens": 4_096 }),
            tools: vec![
                tool("exec_command", None, "exec_command", false),
                tool("apply_patch", None, "apply_patch", true),
                tool("mcp__local_graph__search", Some("mcp__local_graph"), "search", false),
            ],
            summary: false,
            json: false,
            stream: true,
            unknown: false,
            told_at_most: u64::MAX,
        }
    }

    /// The events that `pieces` become, as Codex reads them.
    fn told(asked: &Asked, pieces: &[Value]) -> Vec<Value> {
        let mut telling = Telling::new(asked, "local/small");
        let mut bytes = telling.begin();
        pieces.iter().for_each(|piece| bytes.extend(telling.hear(piece)));
        bytes.extend(telling.end());
        let text = String::from_utf8(bytes).unwrap();
        text.split("\n\n")
            .filter(|event| !event.is_empty())
            .map(|event| {
                let (kind, data) = event.split_once("\ndata: ").unwrap();
                let data: Value = serde_json::from_str(data).unwrap();
                assert_eq!(kind.strip_prefix("event: "), data["type"].as_str());
                data
            })
            .collect()
    }

    fn says(text: &str) -> Value {
        json!({ "choices": [{ "index": 0, "delta": { "content": text } }] })
    }

    #[test]
    fn a_call_that_came_as_text_is_called_and_not_shown() {
        let asked = asked();
        let pieces: Vec<Value> = [
            "I look at ",
            "the branches.\n\n`",
            "``json\n{\"na",
            "me\": \"exec_command\", ",
        ]
        .into_iter()
        .chain(["\"arguments\": {\"cmd\": ", "\"git branch\"}}\n", "```"])
        .map(says)
        .chain([ends("stop")])
        .collect();
        let events = told(&asked, &pieces);
        let shown: String = events.iter().filter_map(|event| event["delta"].as_str()).collect();
        assert_eq!(shown.trim_end(), "I look at the branches.");
        let items: Vec<&Value> = events
            .iter()
            .filter(|event| event["type"] == "response.output_item.done")
            .map(|event| &event["item"])
            .collect();
        assert_eq!(items[0]["content"][0]["text"], "I look at the branches.");
        assert_eq!(
            (&items[1]["type"], &items[1]["name"]),
            (&json!("function_call"), &json!("exec_command"))
        );
        assert_eq!(items[1]["arguments"], r#"{"cmd":"git branch"}"#);
        assert_eq!(items.len(), 2);

        // Code and JSON of an answer come as they are, all of them.
        let text = "Here it is:\n```json\n{\"name\": \"shop\"}\n```\nand\n```rust\nfn main() {}\n```\nDone.";
        let pieces: Vec<Value> = text.split_inclusive(' ').map(says).chain([ends("stop")]).collect();
        let events = told(&asked, &pieces);
        let shown: String = events.iter().filter_map(|event| event["delta"].as_str()).collect();
        assert_eq!(shown, text);
    }

    fn ends(why: &str) -> Value {
        json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": why }] })
    }

    fn calls(index: u64, name: Value, arguments: Value) -> Value {
        json!({ "choices": [{ "delta": { "tool_calls": [{ "index": index, "id": "x", "type": "function",
            "function": { "name": name, "arguments": arguments } }] } }] })
    }

    fn kinds(events: &[Value]) -> Vec<&str> {
        let short = |event: &Value| event["type"].as_str().map(|kind| kind.len()).unwrap_or(0);
        assert!(events.iter().all(|event| short(event) > 9));
        events
            .iter()
            .map(|event| &event["type"].as_str().unwrap()["response.".len()..])
            .collect()
    }

    fn text_of(events: &[Value]) -> String {
        let deltas = events
            .iter()
            .filter(|event| event["type"] == "response.output_text.delta");
        deltas.map(|event| event["delta"].as_str().unwrap()).collect()
    }

    fn items(events: &[Value]) -> Vec<&Value> {
        let last = events.last().unwrap();
        assert_eq!(last["type"], "response.completed");
        let done: Vec<&Value> = events
            .iter()
            .filter(|event| event["type"] == "response.output_item.done")
            .map(|event| &event["item"])
            .collect();
        let whole: Vec<&Value> = last["response"]["output"].as_array().unwrap().iter().collect();
        assert_eq!(done, whole);
        done
    }

    #[test]
    fn words_arrive_as_they_are_said() {
        let usage = json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 7,
            "prompt_tokens_details": { "cached_tokens": 800 } } });
        // So much is looked at before the first word goes out.
        let begins = "Hel".repeat(80);
        let events = told(&asked(), &[says(&begins), says("lo"), ends("stop"), usage]);
        let want = [
            "created",
            "output_item.added",
            "output_text.delta",
            "output_text.delta",
            "output_item.done",
            "completed",
        ];
        assert_eq!(kinds(&events), want);
        let whole = format!("{begins}lo");
        assert_eq!(text_of(&events), whole);
        let item = items(&events)[0];
        assert_eq!(
            (&item["role"], &item["content"][0]["text"]),
            (&json!("assistant"), &json!(whole))
        );
        assert_eq!(item["id"], events[1]["item"]["id"]);
        let usage = &events[5]["response"]["usage"];
        assert_eq!(
            (&usage["input_tokens"], &usage["total_tokens"]),
            (&json!(900), &json!(907))
        );
        assert_eq!(usage["input_tokens_details"]["cached_tokens"], 800);
    }

    #[test]
    fn calls_get_the_names_and_forms_of_codex() {
        let patch = json!({ "input": "*** Add File: a.txt\n+a" }).to_string();
        let events = told(
            &asked(),
            &[
                says("I look."),
                calls(0, json!("exec_command"), json!("{\"cmd\":")),
                calls(0, Value::Null, json!("\"ls\"}")),
                calls(1, json!("mcp__local_graph__search"), json!({ "query": "login" })),
                calls(2, json!("apply_patch"), json!(patch)),
                calls(3, json!("no_such_tool"), json!("")),
                ends("tool_calls"),
            ],
        );
        let items = items(&events);
        assert_eq!(items.len(), 5);
        assert_eq!(
            (&items[1]["type"], &items[1]["arguments"]),
            (&json!("function_call"), &json!("{\"cmd\":\"ls\"}"))
        );
        assert_eq!(
            (&items[2]["name"], &items[2]["namespace"]),
            (&json!("search"), &json!("mcp__local_graph"))
        );
        assert_eq!(items[2]["arguments"], "{\"query\":\"login\"}");
        assert_eq!(items[3]["type"], "custom_tool_call");
        assert_eq!(
            items[3]["input"],
            "*** Begin Patch\n*** Add File: a.txt\n+a\n*** End Patch"
        );
        // Codex itself says that there is no such tool, and the model reads it.
        assert_eq!(
            (&items[4]["name"], &items[4]["arguments"]),
            (&json!("no_such_tool"), &json!("{}"))
        );
        // OpenAI would refuse the conversation for a name with other signs.
        let events = told(
            &asked(),
            &[
                calls(0, json!("functions.exec command"), json!("{}")),
                ends("tool_calls"),
            ],
        );
        let name = self::items(&events)[0]["name"].as_str().unwrap();
        assert!(name.starts_with("functions_exec_command_") && name.len() < 40, "{name}");
        let ids: std::collections::HashSet<&str> =
            items[1..].iter().filter_map(|item| item["call_id"].as_str()).collect();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn calls_with_one_number_are_told_apart_by_their_ids() {
        let call = |id: Value, name: Value, arguments: &str| {
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": id,
                "function": { "name": name, "arguments": arguments } }] } }] })
        };
        let name = || json!("exec_command");
        let arguments = |pieces: &[Value]| -> Vec<Value> {
            let events = told(&asked(), pieces);
            items(&events).iter().map(|item| item["arguments"].clone()).collect()
        };
        // Two whole calls.
        let two = [
            call(json!("a"), name(), "{\"cmd\":\"ls\"}"),
            call(json!("b"), name(), "{\"cmd\":\"pwd\"}"),
        ];
        assert_eq!(arguments(&two), ["{\"cmd\":\"ls\"}", "{\"cmd\":\"pwd\"}"]);
        // One in pieces, with its name and its id in each, or only in the first.
        let again = [
            call(json!("a"), name(), "{\"cmd\":"),
            call(json!("a"), name(), "\"ls\"}"),
        ];
        assert_eq!(arguments(&again), ["{\"cmd\":\"ls\"}"]);
        let once = [
            call(json!("a"), name(), "{\"cmd\":"),
            call(json!(""), Value::Null, "\"ls\"}"),
        ];
        assert_eq!(arguments(&once), ["{\"cmd\":\"ls\"}"]);
    }

    #[test]
    fn codex_hears_of_a_length_that_starts_no_useless_compaction() {
        let usage = json!({ "usage": { "prompt_tokens": 9_000, "completion_tokens": 100 } });
        let used = |most: u64| {
            let asked = Asked {
                told_at_most: most,
                ..asked()
            };
            let events = told(&asked, &[says("Yes."), ends("stop"), usage.clone()]);
            events.last().unwrap()["response"]["usage"].clone()
        };
        assert_eq!(used(u64::MAX)["total_tokens"], 9_100);
        let less = used(4_000);
        assert_eq!(
            (&less["input_tokens"], &less["total_tokens"]),
            (&json!(9_000), &json!(4_000))
        );
    }

    #[test]
    fn what_a_model_thinks_is_not_its_answer() {
        let pieces = [
            "\n<thi",
            "nk>first the",
            " file</th",
            "ink>\n\nDone",
            " <think> is a tag",
        ]
        .map(says);
        let events = told(&asked(), &pieces);
        assert_eq!(text_of(&events), "Done <think> is a tag");
        // Text that only looks like a mark at first is said.
        assert_eq!(text_of(&told(&asked(), &["<th", "e> end"].map(says))), "<the> end");
        assert_eq!(text_of(&told(&asked(), &["<", "th"].map(says))), "<th");
        let own = json!({ "choices": [{ "delta": { "reasoning_content": "abcdefghij" } }] });
        let usage = json!({ "usage": { "prompt_tokens": 1, "completion_tokens": 30 } });
        let events = told(&asked(), &[own, says("12345"), ends("stop"), usage]);
        let used = &events.last().unwrap()["response"]["usage"];
        assert_eq!(used["output_tokens_details"]["reasoning_tokens"], 20);
        assert_eq!(text_of(&events), "12345");
    }

    #[test]
    fn an_answer_that_is_not_whole_says_so() {
        let events = told(&asked(), &[says("Half a"), ends("length")]);
        assert!(text_of(&events).starts_with("Half a\n\n[The answer ends here because it had 4096 tokens."));
        let thought = json!({ "choices": [{ "delta": { "reasoning_content": "hm" } }] });
        let events = told(&asked(), &[thought, ends("length")]);
        assert!(text_of(&events).contains("wrote nothing"));
        assert!(text_of(&told(&asked(), &[ends("stop")])).contains("empty answer"));
        // A call that was cut off is not made.
        let cut = [calls(0, json!("exec_command"), json!("{\"cmd\":\"rm")), ends("length")];
        let events = told(&asked(), &cut);
        assert!(items(&events).iter().all(|item| item["type"] == "message"));
        assert!(text_of(&events).contains("ends here"));
    }

    #[test]
    fn a_summary_and_json_come_in_one_piece() {
        let mut wanted = asked();
        wanted.summary = true;
        let events = told(
            &wanted,
            &[says("<think>hm</think>The user "), says("asked. "), ends("stop")],
        );
        assert_eq!(kinds(&events), ["created", "output_item.done", "completed"]);
        let item = items(&events)[0];
        assert_eq!(item["type"], "compaction");
        assert_eq!(item["encrypted_content"], format!("{SUMMARY}The user asked."));
        let mut wanted = asked();
        wanted.json = true;
        let events = told(&wanted, &[says("```json\n{\"ok\":"), says("true}\n```"), ends("stop")]);
        assert_eq!(items(&events)[0]["content"][0]["text"], "{\"ok\":true}");
    }

    #[test]
    fn one_who_does_not_stream_gets_all_at_once() {
        let mut wanted = asked();
        wanted.stream = false;
        let mut telling = Telling::new(&wanted, "local/small");
        assert!(telling.begin().is_empty() && telling.still().is_empty());
        assert!(telling.hear(&says("Hello")).is_empty());
        let response: Value = serde_json::from_slice(&telling.end()).unwrap();
        assert_eq!(
            (&response["status"], &response["output"][0]["content"][0]["text"]),
            (&json!("completed"), &json!("Hello"))
        );
        let error: Value = serde_json::from_slice(&telling.failed(&Why::TooLong("long".into()))).unwrap();
        assert_eq!(error["error"]["code"], "context_length_exceeded");
    }

    #[test]
    fn patches_get_their_frame_and_lose_what_is_around_them() {
        let whole = "*** Begin Patch\n*** Delete File: a\n*** End Patch";
        for patch in [
            whole,
            "```\n*** Begin Patch\n*** Delete File: a\n*** End Patch\n```",
            "```diff\n*** Begin Patch\n*** Delete File: a\n```",
            "\n*** Delete File: a\n",
        ] {
            assert_eq!(framed(patch), whole, "{patch}");
        }
        assert_eq!(framed("--- a\n+++ b"), "--- a\n+++ b");
    }
}
