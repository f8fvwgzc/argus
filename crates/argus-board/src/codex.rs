//! `codex exec --json`: its arguments, and the lines it prints
//! (codex-rs/exec/src/exec_events.rs). An event this version does not know is
//! skipped, so a newer Codex still runs.

use crate::cli::{Dialect, Start, GRAPH};
use crate::events::{error_text, is_thread_id, plain_values, shown_path, text_of, Event};
use crate::model::Mode;
use argus_providers::{Heard, Tokens};
use serde_json::Value;
use std::ffi::OsString;
use std::path::Path;

pub(crate) const DIALECT: Dialect = Dialect {
    args,
    read,
    lost: "no rollout found",
    signed_out: &["Not logged in", "401 Unauthorized", "sign in again"],
    key: "CODEX_API_KEY",
    env: &[],
    counts_thread: true,
};

/// `codex exec --json -s <sandbox> -C <dir> [--skip-git-repo-check] [-m <model>]
/// [-c model_reasoning_effort="<effort>"] [-c mcp_servers.local_graph.url="<url>"]
/// [-c <key>=<value>]... [resume <id>] -`.
///
/// The options stand before `resume`, which has no such options itself; Codex
/// applies them to the resumed thread (codex-rs/exec/src/lib.rs,
/// `thread_resume_params_from_config`). Where no model or effort is chosen, a
/// thread that goes on has the one of Codex's settings of now with Codex 0.160,
/// and the one it had with 0.180. The graph tools are this daemon's, whether the
/// user connected Codex to it, to another one, or to none; so is the address for
/// the model, unless Codex's settings name one.
fn args(start: &Start) -> Vec<OsString> {
    let sandbox = match start.mode {
        Mode::Discuss | Mode::Plan => "read-only",
        Mode::Work => "workspace-write",
    };
    let mut args: Vec<OsString> = ["exec", "--json", "-s", sandbox, "-C"].map(OsString::from).into();
    args.push(start.dir.clone().into());
    if !start.git {
        args.push("--skip-git-repo-check".into());
    }
    if !start.pick.model.is_empty() {
        args.extend(["-m".into(), start.pick.model.clone().into()]);
    }
    if !start.pick.effort.is_empty() {
        let effort = format!("model_reasoning_effort=\"{}\"", start.pick.effort);
        args.extend(["-c".into(), effort.into()]);
    }
    if let Some(url) = start.graph_url() {
        // Nothing in it has to be escaped in a TOML string: the folder is encoded.
        args.extend(["-c".into(), format!("mcp_servers.{GRAPH}.url=\"{url}\"").into()]);
    }
    for (key, value) in &start.options {
        // TOML writes a text or a number as JSON does.
        args.extend(["-c".into(), format!("{key}={value}").into()]);
    }
    if let Some(thread) = &start.thread {
        args.extend(["resume".into(), thread.into()]);
    }
    args.push("-".into());
    args
}

fn read(event: &Value, dir: &Path) -> Vec<Event> {
    match event["type"].as_str().unwrap_or("") {
        "thread.started" => match event["thread_id"].as_str() {
            Some(id) if is_thread_id(id) => vec![Event::Thread(id.to_string())],
            _ => Vec::new(),
        },
        "turn.started" => vec![Event::Turn],
        "turn.completed" => vec![Event::Used(tokens(&event["usage"])), Event::Done],
        "turn.failed" => vec![Event::Failed(message(&event["error"]))],
        "error" => vec![Event::Error(message(event))],
        "item.started" => item(&event["item"], false, dir).into_iter().collect(),
        "item.completed" => item(&event["item"], true, dir).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn message(error: &Value) -> String {
    error_text(error["message"].as_str().unwrap_or(""))
}

fn tokens(usage: &Value) -> Tokens {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    Tokens {
        input: count("input_tokens"),
        cached: count("cached_input_tokens"),
        output: count("output_tokens"),
        reasoning: count("reasoning_output_tokens"),
    }
}

fn item(item: &Value, complete: bool, dir: &Path) -> Option<Event> {
    let text = |key: &str| item[key].as_str().unwrap_or("").to_string();
    let id = text("id");
    let (name, args, output) = match item["type"].as_str()? {
        "agent_message" if complete => return Some(Event::Heard(Heard::Text { id, text: text("text") })),
        "reasoning" if complete => return Some(Event::Heard(Heard::Reasoning { id, text: text("text") })),
        "command_execution" => {
            let output = text("aggregated_output");
            let output = match item["exit_code"].as_i64() {
                None | Some(0) => output,
                Some(code) => format!("{}\nExit code {code}", output.trim_end()),
            };
            ("shell".to_string(), inner_command(&text("command")).to_string(), output)
        }
        "file_change" => ("edit".to_string(), changed_files(&item["changes"], dir), String::new()),
        "mcp_tool_call" => {
            let output = match item["error"]["message"].as_str() {
                Some(error) => error.to_string(),
                None => text_of(&item["result"]["content"]),
            };
            (text("tool"), plain_values(&item["arguments"]), output)
        }
        "web_search" => ("web_search".to_string(), text("query"), String::new()),
        _ => return None,
    };
    Some(Event::Heard(Heard::Tool {
        id,
        name,
        args,
        output: complete.then_some(output),
        ms: None,
        ok: !matches!(item["status"].as_str(), Some("failed" | "declined")),
    }))
}

/// `cargo test` of `/bin/zsh -lc 'cargo test'`: Codex wraps each command in the
/// user's shell.
fn inner_command(command: &str) -> &str {
    let Some((shell, rest)) = command.split_once(' ') else {
        return command;
    };
    let inner = rest.strip_prefix("-lc ").or_else(|| rest.strip_prefix("-c "));
    let Some(inner) = inner.filter(|_| shell.ends_with("sh")) else {
        return command;
    };
    ['\'', '"']
        .iter()
        .find_map(|q| inner.strip_prefix(*q)?.strip_suffix(*q))
        .unwrap_or(inner)
}

/// `src/a.rs and 2 more files`.
fn changed_files(changes: &Value, dir: &Path) -> String {
    let changes = changes.as_array().into_iter().flatten();
    let paths: Vec<&str> = changes.filter_map(|change| change["path"].as_str()).collect();
    let Some(first) = paths.first() else {
        return String::new();
    };
    let shown = shown_path(first, dir);
    match paths.len() {
        1 => shown,
        2 => format!("{shown} and 1 more file"),
        n => format!("{shown} and {} more files", n - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::example;
    use argus_providers::ProviderId;
    use serde_json::json;

    fn arguments(start: &Start) -> String {
        let args = args(start).into_iter().map(|a| a.into_string().unwrap());
        args.collect::<Vec<_>>().join("|")
    }

    #[test]
    fn the_arguments() {
        let codex = |mode, thread| example(ProviderId::Codex, mode, thread);
        assert_eq!(
            arguments(&codex(Mode::Discuss, None)),
            "exec|--json|-s|read-only|-C|/w t|-"
        );
        let mut start = codex(Mode::Plan, None);
        start.git = false;
        assert_eq!(
            arguments(&start),
            "exec|--json|-s|read-only|-C|/w t|--skip-git-repo-check|-"
        );
        let mut start = codex(Mode::Work, Some("id-1"));
        start.pick.model = "gpt-6-luna".into();
        start.pick.effort = "high".into();
        start.mcp_url = Some("http://127.0.0.1:1/mcp".into());
        assert_eq!(
            arguments(&start),
            "exec|--json|-s|workspace-write|-C|/w t|-m|gpt-6-luna|-c|model_reasoning_effort=\"high\"|\
             -c|mcp_servers.local_graph.url=\"http://127.0.0.1:1/mcp?repo=/w%20t\"|resume|id-1|-"
        );
        let mut start = codex(Mode::Discuss, Some("id-1"));
        start.options = vec![
            ("openai_base_url".into(), json!("http://127.0.0.1:1/v1")),
            ("model_auto_compact_token_limit".into(), json!(150_000)),
            ("approval_policy".into(), json!("never")),
        ];
        assert_eq!(
            arguments(&start),
            "exec|--json|-s|read-only|-C|/w t|-c|openai_base_url=\"http://127.0.0.1:1/v1\"|\
             -c|model_auto_compact_token_limit=150000|-c|approval_policy=\"never\"|resume|id-1|-"
        );
    }

    fn one(event: Value) -> Event {
        let mut events = read(&event, Path::new("/w"));
        assert_eq!(events.len(), 1, "{event}");
        events.remove(0)
    }

    #[test]
    fn events_are_read_and_unknown_ones_skipped() {
        let id = "0199a213-81c0-7800-8aa1-bbab2a035a53";
        assert_eq!(
            one(json!({ "type": "thread.started", "thread_id": id })),
            Event::Thread(id.into())
        );
        assert_eq!(one(json!({ "type": "turn.started" })), Event::Turn);
        let usage = json!({ "input_tokens": 9, "cached_input_tokens": 5, "cache_write_input_tokens": 1,
                            "output_tokens": 3, "reasoning_output_tokens": 2 });
        let tokens = Tokens {
            input: 9,
            cached: 5,
            output: 3,
            reasoning: 2,
        };
        assert_eq!(
            read(&json!({ "type": "turn.completed", "usage": usage }), Path::new("/w")),
            [Event::Used(tokens), Event::Done]
        );
        assert_eq!(
            one(json!({ "type": "turn.failed", "error": { "message": "no credit" } })),
            Event::Failed("no credit".into())
        );
        assert_eq!(
            one(json!({ "type": "error", "message": "Reconnecting" })),
            Event::Error("Reconnecting".into())
        );
        for unknown in [
            json!({ "type": "thread.started", "thread_id": "--last" }),
            json!({ "type": "sub_agent.paused", "item": 3 }),
            json!({ "type": "item.completed", "item": { "type": "hologram" } }),
            json!({ "type": "item.started", "item": { "type": "agent_message", "text": "half" } }),
            json!(7),
        ] {
            assert_eq!(read(&unknown, Path::new("/w")), [], "{unknown}");
        }
    }

    /// The tool step in an item: its name, arguments, output and whether it went well.
    fn step(kind: &str, item: Value) -> (String, String, Option<String>, bool) {
        match one(json!({ "type": kind, "item": item })) {
            Event::Heard(Heard::Tool {
                name, args, output, ok, ..
            }) => (name, args, output, ok),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn steps_have_their_arguments_and_output() {
        let begun = |command: &str| {
            step(
                "item.started",
                json!({ "type": "command_execution", "command": command, "aggregated_output": "",
                        "exit_code": null, "status": "in_progress" }),
            )
        };
        assert_eq!(
            begun("/bin/zsh -lc 'cargo test'"),
            ("shell".into(), "cargo test".into(), None, true)
        );
        assert_eq!(begun("bash -lc \"ls\nwc\"").1, "ls\nwc");
        assert_eq!(begun("git -c x=y status").1, "git -c x=y status");
        let failed = json!({ "type": "command_execution", "command": "cargo test", "aggregated_output": "1 failed\n",
                             "exit_code": 101, "status": "failed" });
        assert_eq!(
            step("item.completed", failed),
            (
                "shell".into(),
                "cargo test".into(),
                Some("1 failed\nExit code 101".into()),
                false
            )
        );
        let changes = json!([{ "path": "/w/src/a.rs", "kind": "update" }, { "path": "b" }, { "path": "c" }]);
        let edit = json!({ "type": "file_change", "changes": changes, "status": "completed" });
        assert_eq!(
            step("item.completed", edit),
            (
                "edit".into(),
                "src/a.rs and 2 more files".into(),
                Some(String::new()),
                true
            )
        );
        let call = |rest: Value| {
            let mut call = json!({ "type": "mcp_tool_call", "server": "local_graph", "tool": "search_symbols",
                                   "arguments": { "query": "total_due" } });
            call.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            step("item.completed", call)
        };
        let answer = json!({ "result": { "content": [{ "type": "text", "text": "3 found" }] }, "status": "completed" });
        assert_eq!(
            call(answer),
            (
                "search_symbols".into(),
                "total_due".into(),
                Some("3 found".into()),
                true
            )
        );
        let refused = json!({ "result": null, "error": { "message": "no graph" }, "status": "failed" });
        assert_eq!(call(refused).2.as_deref(), Some("no graph"));
        let said =
            json!({ "type": "item.completed", "item": { "id": "i", "type": "agent_message", "text": "Done.\nAll" } });
        assert_eq!(
            one(said),
            Event::Heard(Heard::Text {
                id: "i".into(),
                text: "Done.\nAll".into()
            })
        );
    }
}
