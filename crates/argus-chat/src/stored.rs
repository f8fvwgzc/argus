//! What is read of a chat that is not open here: its turns, which Codex gives
//! out while another Codex writes to it, and what only the end of its file says.

use crate::access::Access;
use crate::items::{self, Tokens};
use crate::server::{Failure, Server};
use crate::thread::Usage;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// The newest turns of a chat that are shown, and how many Codex is asked for
/// at once: their output comes with them, in one line.
const TURNS: usize = 100;
const TURNS_AT_ONCE: usize = 25;
/// How long Codex may read.
const READ: Duration = Duration::from_secs(20);
/// Bytes of a file's end that are read for a list of chats, and for one chat.
pub(crate) const FOR_A_LIST: u64 = 64 * 1024;
pub(crate) const FOR_A_CHAT: u64 = 16 * 1024 * 1024;

/// Size and time of a file, to see whether it changed.
pub(crate) type Stamp = (u64, Option<SystemTime>);

pub(crate) fn stamp(file: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// The newest turns of a thread, oldest first, and whether there are more
/// before them. Codex reads them without opening the thread.
pub(crate) fn turns(server: &Server, id: &str) -> Result<(Vec<Value>, bool), Failure> {
    let mut turns = Vec::new();
    let mut next = Value::Null;
    let mut limit = TURNS_AT_ONCE;
    loop {
        let ask =
            json!({ "threadId": id, "cursor": next, "limit": limit, "sortDirection": "desc", "itemsView": "full" });
        let page = match server.ask("thread/turns/list", ask, READ) {
            Err(failure) if limit > 1 && failure.says("too long") => {
                limit = 1;
                continue;
            }
            // One turn alone is too long: show what came after it.
            Err(failure) if !turns.is_empty() && failure.says("too long") => break,
            page => page?,
        };
        turns.extend(page["data"].as_array().cloned().unwrap_or_default());
        next = page["nextCursor"].clone();
        if next.is_null() || turns.len() >= TURNS {
            break;
        }
    }
    turns.reverse();
    Ok((turns, !next.is_null()))
}

/// What the end of a thread's file says that Codex does not give out.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tail {
    pub access: Option<Access>,
    /// The turn that had it. Empty when it was picked after the last one.
    pub turn: String,
    pub usage: Option<Usage>,
    /// The last message of the model.
    pub last: String,
    /// The turns in it, by their ids.
    pub turns: HashMap<String, Took>,
}

/// What a turn was done with, and what it took.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Took {
    pub model: String,
    pub effort: String,
    pub tokens: Option<Tokens>,
}

/// Read the last `max` bytes of `file`. What cannot be read is left out.
pub(crate) fn tail(file: &Path, max: u64) -> Tail {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(file)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(max)))?;
        let mut end = Vec::new();
        file.take(max).read_to_end(&mut end)?;
        if len > max {
            // The first line is cut.
            let first = end.iter().position(|b| *b == b'\n').map_or(end.len(), |i| i + 1);
            end.drain(..first);
        }
        Ok(end)
    };
    let mut tail = Tail::default();
    let mut turn = Running::default();
    for line in read().unwrap_or_default().split(|b| *b == b'\n') {
        if let Some(line) = told(line, &NEEDED) {
            tail.take(&line, &mut turn);
        }
    }
    tail
}

/// The same for a chat that can go on, which has to keep its level. That stands where a turn
/// begins, and a turn with some pictures is longer than what is read: then it is looked for in
/// all of the file.
pub(crate) fn tail_with_level(file: &Path, max: u64) -> Tail {
    let mut tail = tail(file, max);
    let is_longer = std::fs::metadata(file).is_ok_and(|meta| meta.len() > max);
    if tail.access.is_none() && is_longer {
        let mut all = Tail::default();
        let lines = File::open(file).map(|file| BufReader::new(file).split(b'\n'));
        for line in lines.into_iter().flatten().map_while(Result::ok) {
            if let Some(line) = told(&line, &NEEDED[..2]) {
                all.take(&line, &mut Running::default());
            }
        }
        (tail.access, tail.turn) = (all.access, all.turn);
    }
    tail
}

/// Whether the user or the model said `word`, given in small letters. Codex also searches what it
/// puts in front of each chat by itself: the text of `AGENTS.md`, the folder, the shell. `None`
/// when the file cannot be read, as one that Codex has packed.
pub(crate) fn is_said(file: &Path, word: &str) -> Option<bool> {
    let lines = BufReader::new(File::open(file).ok()?).split(b'\n');
    let mut said = lines.map_while(Result::ok).filter_map(|line| told(&line, &SAID));
    Some(said.any(|line| {
        let (event, item) = (&line["payload"], &line["payload"]["item"]);
        let texts = [&event["message"], &item["text"]].map(|text| text.as_str().unwrap_or(""));
        let has = |text: &str| text.to_lowercase().contains(word);
        line["type"] == "event_msg" && (texts.into_iter().any(has) || has(&items::texts(&item["content"])))
    }))
}

/// The kinds of lines with what the user and the model said: first those of an older Codex.
const SAID: [&str; 5] = [
    "\"type\":\"user_message\"",
    "\"type\":\"agent_message\"",
    "\"type\":\"UserMessage\"",
    "\"type\":\"AgentMessage\"",
    "\"type\":\"Plan\"",
];

/// The turn the lines are of, and what the thread had used before it.
#[derive(Default)]
struct Running {
    id: String,
    before: Option<Tokens>,
}

/// The kinds of lines that are needed here. The first two say the level.
const NEEDED: [&str; 8] = [
    "\"type\":\"turn_context\"",
    "\"type\":\"thread_settings_applied\"",
    "\"type\":\"task_started\"",
    "\"type\":\"task_complete\"",
    "\"type\":\"turn_aborted\"",
    "\"type\":\"token_count\"",
    "\"type\":\"agent_message\"",
    "\"type\":\"AgentMessage\"",
];

/// The line, when it is of one of the `kinds`. Most are not, and some are long: only
/// their start is looked at.
fn told(line: &[u8], kinds: &[&str]) -> Option<Value> {
    const START: usize = 400;
    let start = String::from_utf8_lossy(&line[..line.len().min(START)]);
    let needed = kinds.iter().any(|kind| start.contains(kind));
    needed.then(|| serde_json::from_slice(line).ok()).flatten()
}

impl Tail {
    fn take(&mut self, line: &Value, turn: &mut Running) {
        let payload = &line["payload"];
        let text = |key: &str| payload[key].as_str().unwrap_or("").to_string();
        let access = |of: &Value| {
            let sandbox = of["sandbox_policy"]["type"].as_str().unwrap_or("");
            let profile = of["active_permission_profile"]["id"].as_str().unwrap_or("");
            Access::of(&of["approval_policy"], &of["approvals_reviewer"], sandbox, profile)
        };
        if line["type"] == "turn_context" {
            (self.access, self.turn) = (Some(access(payload)), text("turn_id"));
            let took = self.turns.entry(text("turn_id")).or_default();
            (took.model, took.effort) = (text("model"), text("effort"));
            return;
        }
        match payload["type"].as_str() {
            Some("task_started") => {
                *turn = Running {
                    id: text("turn_id"),
                    before: self.usage.map(|usage| usage.total),
                };
            }
            Some("token_count") => {
                let info = &payload["info"];
                let count = |of: &str, key: &str| info[of][key].as_u64().unwrap_or(0);
                let tokens = |of: &str| Tokens {
                    input: count(of, "input_tokens"),
                    cached: count(of, "cached_input_tokens"),
                    output: count(of, "output_tokens"),
                    reasoning: count(of, "reasoning_output_tokens"),
                };
                if info.is_null() {
                    return;
                }
                let total = tokens("total_token_usage");
                let before = turn.before.get_or_insert(total.less(&tokens("last_token_usage")));
                let took = self.turns.entry(turn.id.clone()).or_default();
                took.tokens = Some(total.less(before));
                self.usage = Some(Usage {
                    total,
                    context: count("last_token_usage", "total_tokens"),
                    window: info["model_context_window"].as_u64().unwrap_or(0),
                });
            }
            // Picked in a terminal after that turn, by the name of a profile. A summary only
            // says again what the turn had, and a terminal that just opens the chat says its
            // own settings here: they can take rights away and give none.
            Some("thread_settings_applied") => {
                let picked = &payload["thread_settings"];
                let access = access(picked);
                if picked["active_permission_profile"]["id"].is_string() && access < self.access.unwrap_or_default() {
                    (self.access, self.turn) = (Some(access), String::new());
                }
            }
            Some("agent_message") => self.last = text("message"),
            Some("item_completed") => self.last = items::texts(&payload["item"]["content"]),
            Some("task_complete") => {
                if let Some(last) = payload["last_agent_message"].as_str() {
                    self.last = last.to_string();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: &str, payload: Value) -> String {
        let line = json!({ "timestamp": "2026-12-24T11:16:59.310Z", "ordinal": 1, "type": kind, "payload": payload });
        format!("{line}\n")
    }

    fn event(payload: Value) -> String {
        line("event_msg", payload)
    }

    fn count(total: u64, last: u64) -> String {
        let usage = |n: u64| json!({ "input_tokens": n, "cached_input_tokens": n / 2, "output_tokens": 3, "reasoning_output_tokens": 1, "total_tokens": n + 3 });
        event(
            json!({ "type": "token_count", "info": { "total_token_usage": usage(total),
                      "last_token_usage": usage(last), "model_context_window": 258_400 } }),
        )
    }

    fn turn(id: &str, sandbox: &str) -> String {
        let started = event(json!({ "type": "task_started", "turn_id": id, "started_at": 7 }));
        let context = json!({ "turn_id": id, "approval_policy": "on-request", "sandbox_policy": { "type": sandbox },
                              "model": "gpt-6.2-sol", "effort": "high" });
        started + &line("turn_context", context)
    }

    fn thread() -> String {
        let message = json!({ "type": "AgentMessage", "id": "m", "content": [{ "type": "Text", "text": "Looking" }] });
        [
            turn("T1", "read-only"),
            count(1_000, 1_000),
            count(2_500, 1_500),
            event(json!({ "type": "task_complete", "turn_id": "T1", "last_agent_message": "Done.\nAll." })),
            line(
                "response_item",
                json!({ "type": "message", "text": "\"type\":\"token_count\" in a text" }),
            ),
            "{\"type\":\"token_count\" broken\n".to_string(),
            turn("T2", "workspace-write"),
            event(json!({ "type": "token_count", "info": null })),
            count(3_000, 500),
            event(json!({ "type": "item_completed", "thread_id": "t", "turn_id": "T2", "item": message })),
        ]
        .concat()
    }

    #[test]
    fn the_end_of_a_file_says_what_codex_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rollout.jsonl");
        std::fs::write(&file, thread()).unwrap();
        let all = tail(&file, FOR_A_CHAT);
        assert_eq!((all.access, all.last.as_str()), (Some(Access::Work), "Looking"));
        let usage = all.usage.unwrap();
        assert_eq!((usage.total.input, usage.context, usage.window), (3_000, 503, 258_400));
        let input = |turn: &str| all.turns[turn].tokens.unwrap().input;
        assert_eq!((input("T1"), input("T2")), (2_500, 500));
        assert_eq!(
            (all.turns["T2"].model.as_str(), all.turns["T2"].effort.as_str()),
            ("gpt-6.2-sol", "high")
        );
        // Only the second turn, and of it all but its start.
        let half = tail(&file, thread().len() as u64 - thread().find("\"T2\"").unwrap() as u64);
        assert_eq!((half.access, half.usage), (Some(Access::Work), all.usage));
        assert_eq!(half.turns[""].tokens.unwrap().input, 500);
        for (text, max) in [("", 10), ("{", 10), ("\u{fffd}\n\n", 2), ("no line at all", 3)] {
            std::fs::write(&file, text).unwrap();
            let none = tail(&file, max);
            assert!(none.access.is_none() && none.usage.is_none() && none.turns.is_empty());
        }
        let gone = dir.path().join("gone");
        assert!(tail(&gone, 10).last.is_empty() && tail_with_level(&gone, 10).access.is_none());
        // A turn that is longer than what is read of the file says its level all the same.
        std::fs::write(&file, thread()).unwrap();
        let end = (thread().len() - thread().find("Looking").unwrap()) as u64 + 100;
        assert_eq!(tail(&file, end).access, None);
        let long = tail_with_level(&file, end);
        assert_eq!((long.access, long.turn.as_str()), (Some(Access::Work), "T2"));
        assert_eq!(long.last, tail(&file, end).last);
        // Who answers, and a profile by its name, are a part of its access.
        let profile = |id: &str| ("active_permission_profile", json!({ "id": id }));
        for ((key, value), access) in [
            (("approvals_reviewer", json!("auto_review")), Access::Config),
            (profile("dev"), Access::Config),
            (profile(":read-only"), Access::Ask),
        ] {
            let context =
                json!({ "approval_policy": "on-request", "sandbox_policy": { "type": "read-only" }, key: value });
            std::fs::write(&file, line("turn_context", context)).unwrap();
            assert_eq!(tail(&file, FOR_A_LIST).access, Some(access));
        }
        // Fewer rights that were picked after the last turn count, when they have a name. More
        // do not: a terminal says its own as soon as it opens the chat.
        let (asks, works) = (turn("T1", "read-only"), turn("T2", "workspace-write"));
        for (before, picked, access, of) in [
            (&works, json!({ "id": ":read-only" }), Some(Access::Ask), ""),
            (&works, json!({ "id": ":workspace" }), Some(Access::Work), "T2"),
            (&works, json!({ "id": ":danger-full-access" }), Some(Access::Work), "T2"),
            (&works, Value::Null, Some(Access::Work), "T2"),
            (&asks, json!({ "id": ":workspace" }), Some(Access::Ask), "T1"),
            (&asks, json!({ "id": "argus-read-only" }), Some(Access::Read), ""),
            // Of a copy without a message nothing else is known.
            (
                &String::new(),
                json!({ "id": "argus-read-only" }),
                Some(Access::Read),
                "",
            ),
            (&String::new(), json!({ "id": ":workspace" }), None, ""),
        ] {
            let set = json!({ "approval_policy": "on-request", "approvals_reviewer": "user", "active_permission_profile": picked });
            let applied = event(json!({ "type": "thread_settings_applied", "thread_settings": set }));
            std::fs::write(&file, before.clone() + &applied).unwrap();
            let tail = tail(&file, FOR_A_LIST);
            assert_eq!((tail.access, tail.turn.as_str()), (access, of), "{picked}");
        }
        // It is compared with the turn also when only the end of the file is read.
        let set = json!({ "approval_policy": "on-request", "approvals_reviewer": "user", "active_permission_profile": { "id": ":workspace" } });
        let applied = event(json!({ "type": "thread_settings_applied", "thread_settings": set }));
        std::fs::write(&file, asks + &applied).unwrap();
        let end = applied.len() as u64 + 10;
        assert_eq!(tail(&file, end).access, None);
        assert_eq!(tail_with_level(&file, end).access, Some(Access::Ask));
    }
}
