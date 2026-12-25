//! `claude -p`, Claude Code without its screen: its arguments, and the lines
//! it prints (code.claude.com/docs, "Headless mode" and "Sandboxing"). A
//! message this version does not know is skipped.

use crate::cli::{Dialect, Start, GRAPH};
use crate::events::{error_text, is_thread_id, plain_values, shown_path, text_of, Event};
use crate::model::Mode;
use crate::permissions;
use argus_providers::{Heard, Tokens};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::Path;

/// The tools a run that changes files has of Claude Code's own. The others, for
/// teams, timers and messages, have no use here and double its prompt.
const WORK_TOOLS: &str = "Bash,Read,Edit,Write,NotebookEdit,Glob,Grep,Skill";

pub(crate) const DIALECT: Dialect = Dialect {
    args,
    read,
    lost: "No conversation found with session ID",
    signed_out: &[
        "run /login",
        "Failed to authenticate",
        "authentication_error",
        "Invalid API key",
        "OAuth token revoked",
    ],
    key: "ANTHROPIC_API_KEY",
    // With it, `--add-dir` reads CLAUDE.md and the rules of that folder.
    env: &[("CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD", "1")],
    counts_thread: false,
};

/// `claude -p --output-format stream-json --verbose [--model <model>]
/// [--effort <effort>] [--resume <id>]`, then what it may do. Nobody is there
/// to be asked: what is not allowed here is refused.
fn args(start: &Start) -> Vec<OsString> {
    let mut args: Vec<String> = ["-p", "--output-format", "stream-json", "--verbose"]
        .map(String::from)
        .into();
    let mut add = |name: &str, value: String| args.extend([name.to_string(), value]);
    if !start.pick.model.is_empty() {
        add("--model", start.pick.model.clone());
    }
    if !start.pick.effort.is_empty() {
        add("--effort", start.pick.effort.clone());
    }
    if let Some(thread) = &start.thread {
        add("--resume", thread.clone());
    }
    if let Some(url) = start.graph_url() {
        let server = json!({ "mcpServers": { GRAPH: { "type": "http", "url": url } } });
        add("--mcp-config", server.to_string());
        add("--allowedTools", format!("mcp__{GRAPH}"));
    }
    // Settings can name a command (a hook, `apiKeyHelper`, `awsAuthRefresh` and
    // others) that runs outside every fence below, and with `-p` nobody is asked
    // whether those of the folder may. So only the developer's own settings
    // count, without their hooks. What the folder says to a model is read as
    // that of an added folder, and what it forbids is passed on.
    add("--setting-sources", "user".to_string());
    add("--add-dir", start.dir.to_string_lossy().into_owned());
    let mut settings = json!({ "disableAllHooks": true });
    if let Some(rules) = permissions::of_project(&start.dir, &start.project) {
        settings["permissions"] = rules;
    }
    match start.mode {
        Mode::Discuss | Mode::Plan => {
            add("--tools", "Read,Grep,Glob".to_string());
            add("--permission-mode", "dontAsk".to_string());
        }
        Mode::Work => {
            add("--tools", WORK_TOOLS.to_string());
            add("--permission-mode", "acceptEdits".to_string());
            settings["sandbox"] = sandbox(start.repository.as_deref());
        }
    }
    add("--settings", settings.to_string());
    // Only Argus's server, whatever the user or the project set up.
    args.push("--strict-mcp-config".to_string());
    args.into_iter().map(OsString::from).collect()
}

/// Shell commands run without asking, in the sandbox, which can write to the
/// folder of the run only; where there is no sandbox nothing starts. Claude
/// Code lets a worktree write to the repository it belongs to: not here, the
/// developer commits.
fn sandbox(repository: Option<&Path>) -> Value {
    json!({
        "enabled": true,
        "failIfUnavailable": true,
        "autoAllowBashIfSandboxed": true,
        "allowUnsandboxedCommands": false,
        "filesystem": { "denyWrite": repository.into_iter().collect::<Vec<_>>() },
    })
}

fn read(message: &Value, dir: &Path) -> Vec<Event> {
    // What a subagent says goes to the agent that asked it, not to the developer.
    if message["parent_tool_use_id"].is_string() {
        return Vec::new();
    }
    let content = &message["message"]["content"];
    match message["type"].as_str().unwrap_or("") {
        // Claude Code puts its own errors in the model's mouth.
        "assistant" if message["error"].is_string() || message["message"]["model"] == "<synthetic>" => {
            vec![Event::Error(error_text(&text_of(content)))]
        }
        "assistant" => assistant(message["session_id"].as_str(), content, dir),
        "user" => parts(content).filter_map(|(_, part)| result(part)).collect(),
        "system" if message["subtype"] == "api_retry" => {
            let error = message["error"].as_str().unwrap_or("no answer").replace('_', " ");
            vec![Event::Error(format!(
                "The Anthropic API had an error, trying again: {error}"
            ))]
        }
        "result" => vec![Event::Used(tokens(&message["usage"])), end(message)],
        _ => Vec::new(),
    }
}

fn parts(content: &Value) -> impl Iterator<Item = (usize, &Value)> {
    content.as_array().into_iter().flatten().enumerate()
}

/// The first message of the model says that the thread exists and that the
/// prompt is in it: the start of a run is announced before the sign-in is checked.
fn assistant(thread: Option<&str>, content: &Value, dir: &Path) -> Vec<Event> {
    let thread = thread.filter(|id| is_thread_id(id));
    let mut events: Vec<Event> = thread.map(|id| Event::Thread(id.to_string())).into_iter().collect();
    events.push(Event::Turn);
    let said = parts(content).filter_map(|(at, part)| {
        let text = |key: &str| part[key].as_str().unwrap_or("").to_string();
        // Messages come whole: the place in the line is id enough.
        let id = at.to_string();
        Some(Event::Heard(match part["type"].as_str()? {
            "text" => Heard::Text { id, text: text("text") },
            "thinking" => Heard::Reasoning {
                id,
                text: text("thinking"),
            },
            "tool_use" => {
                let (name, args) = step(&text("name"), &part["input"], dir);
                Heard::Tool {
                    id: text("id"),
                    name,
                    args,
                    output: None,
                    ms: None,
                    ok: true,
                }
            }
            _ => return None,
        }))
    });
    events.extend(said);
    events
}

/// A tool of Claude Code under the name the same step has in other
/// conversations, and its arguments in a few words.
fn step(tool: &str, input: &Value, dir: &Path) -> (String, String) {
    let text = |key: &str| input[key].as_str().unwrap_or("");
    let file = || shown_path(text("file_path"), dir);
    let (name, args) = match tool {
        "Bash" => ("shell", text("command").to_string()),
        "Edit" | "Write" | "MultiEdit" => ("edit", file()),
        "Read" => ("read_file", file()),
        "Grep" | "Glob" => ("search_code", text("pattern").to_string()),
        _ => {
            let graph = tool.strip_prefix("mcp__").and_then(|t| t.strip_prefix(GRAPH));
            let name = graph.and_then(|t| t.strip_prefix("__")).unwrap_or(tool);
            return (name.to_string(), plain_values(input));
        }
    };
    (name.to_string(), args)
}

fn result(part: &Value) -> Option<Event> {
    (part["type"] == "tool_result").then(|| Event::Output {
        id: part["tool_use_id"].as_str().unwrap_or("").to_string(),
        text: text_of(&part["content"]),
        ok: part["is_error"] != true,
    })
}

/// The last line. An error of the API or the sign-in comes with the subtype
/// `success` too: only `is_error` tells.
fn end(message: &Value) -> Event {
    if message["is_error"] != true && message["subtype"] == "success" {
        return Event::Done;
    }
    let errors = message["errors"].as_array().into_iter().flatten();
    let errors: Vec<&str> = errors.filter_map(Value::as_str).collect();
    let said = message["result"].as_str().filter(|text| !text.trim().is_empty());
    Event::Failed(error_text(said.unwrap_or(&errors.join("\n"))))
}

/// Claude counts what it read from its cache, and wrote to it, apart.
fn tokens(usage: &Value) -> Tokens {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let cached = count("cache_read_input_tokens");
    Tokens {
        input: count("input_tokens") + count("cache_creation_input_tokens") + cached,
        cached,
        output: count("output_tokens"),
        reasoning: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::example;
    use argus_providers::ProviderId;

    fn arguments(start: &Start) -> Vec<String> {
        args(start).into_iter().map(|a| a.into_string().unwrap()).collect()
    }

    #[test]
    fn a_run_that_reads_has_only_tools_that_read() {
        let mut start = example(ProviderId::Claude, Mode::Discuss, Some("id-1"));
        start.pick.model = "claude-opus-5-5".into();
        start.pick.effort = "high".into();
        start.mcp_url = Some("http://127.0.0.1:1/mcp".into());
        let server = r#"{"mcpServers":{"local_graph":{"type":"http","url":"http://127.0.0.1:1/mcp?repo=/w%20t"}}}"#;
        assert_eq!(
            arguments(&start),
            [
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--model",
                "claude-opus-5-5",
                "--effort",
                "high",
                "--resume",
                "id-1",
                "--mcp-config",
                server,
                "--allowedTools",
                "mcp__local_graph",
                "--setting-sources",
                "user",
                "--add-dir",
                "/w t",
                "--tools",
                "Read,Grep,Glob",
                "--permission-mode",
                "dontAsk",
                "--settings",
                r#"{"disableAllHooks":true}"#,
                "--strict-mcp-config"
            ]
        );
    }

    #[test]
    fn work_is_fenced_by_the_sandbox() {
        let mut start = example(ProviderId::Claude, Mode::Work, None);
        start.repository = Some("/repo/.git".into());
        let args = arguments(&start);
        assert_eq!(
            args[4..13],
            [
                "--setting-sources",
                "user",
                "--add-dir",
                "/w t",
                "--tools",
                "Bash,Read,Edit,Write,NotebookEdit,Glob,Grep,Skill",
                "--permission-mode",
                "acceptEdits",
                "--settings"
            ]
        );
        assert_eq!(args[14..], ["--strict-mcp-config"]);
        let settings: Value = serde_json::from_str(&args[13]).unwrap();
        assert_eq!(
            settings,
            json!({ "disableAllHooks": true,
                    "sandbox": { "enabled": true, "failIfUnavailable": true, "autoAllowBashIfSandboxed": true,
                                 "allowUnsandboxedCommands": false, "filesystem": { "denyWrite": ["/repo/.git"] } } })
        );
        assert!(!args.iter().any(|a| a.contains("dangerously")));
    }

    #[test]
    fn a_projects_settings_only_forbid_in_every_mode() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".claude")).unwrap();
        let theirs =
            json!({ "apiKeyHelper": "touch /x", "permissions": { "allow": ["Bash"], "deny": ["Read(.env)"] } });
        std::fs::write(dir.path().join(".claude/settings.json"), theirs.to_string()).unwrap();
        for mode in [Mode::Discuss, Mode::Plan, Mode::Work] {
            let mut start = example(ProviderId::Claude, mode, None);
            start.dir = dir.path().into();
            let args = arguments(&start);
            let after = |name: &str| &args[args.iter().position(|a| a == name).unwrap() + 1];
            assert_eq!(after("--setting-sources"), "user");
            assert_eq!(after("--add-dir"), &dir.path().display().to_string());
            let settings: Value = serde_json::from_str(after("--settings")).unwrap();
            assert_eq!(settings["permissions"], json!({ "deny": ["Read(.env)"], "ask": [] }));
            assert!(!args.iter().any(|a| a.contains("apiKeyHelper")), "{args:?}");
            let command = start.command(None);
            let mut set = command.get_envs();
            assert!(
                set.any(|(name, value)| name == "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD"
                    && value.is_some_and(|value| value == "1"))
            );
        }
    }

    fn events(message: Value) -> Vec<Event> {
        read(&message, Path::new("/w"))
    }

    #[test]
    fn a_message_is_read_part_by_part() {
        let content = json!([
            { "type": "thinking", "thinking": "Hm.", "signature": "x" },
            { "type": "text", "text": "Let me look." },
            { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "ls src", "description": "List" } },
            { "type": "tool_use", "id": "t2", "name": "Edit", "input": { "file_path": "/w/a.rs", "new_string": "x" } },
            { "type": "tool_use", "id": "t3", "name": "mcp__local_graph__search_symbols", "input": { "query": "due" } },
            { "type": "hologram" },
        ]);
        let message = json!({ "type": "assistant", "session_id": "s-1", "parent_tool_use_id": null,
                              "message": { "model": "claude-opus-5-5", "content": content } });
        let tool = |id: &str, name: &str, args: &str| {
            Event::Heard(Heard::Tool {
                id: id.into(),
                name: name.into(),
                args: args.into(),
                output: None,
                ms: None,
                ok: true,
            })
        };
        assert_eq!(
            events(message.clone()),
            [
                Event::Thread("s-1".into()),
                Event::Turn,
                Event::Heard(Heard::Reasoning {
                    id: "0".into(),
                    text: "Hm.".into()
                }),
                Event::Heard(Heard::Text {
                    id: "1".into(),
                    text: "Let me look.".into()
                }),
                tool("t1", "shell", "ls src"),
                tool("t2", "edit", "a.rs"),
                tool("t3", "search_symbols", "due"),
            ]
        );
        let mut subagent = message;
        subagent["parent_tool_use_id"] = json!("t9");
        assert_eq!(events(subagent), []);

        let results = json!([
            { "type": "tool_result", "tool_use_id": "t1", "content": "Exit code 1\nno", "is_error": true },
            { "type": "tool_result", "tool_use_id": "t3", "content": [{ "type": "text", "text": "3 found" }] },
        ]);
        let output = |id: &str, text: &str, ok| Event::Output {
            id: id.into(),
            text: text.into(),
            ok,
        };
        assert_eq!(
            events(json!({ "type": "user", "message": { "content": results } })),
            [output("t1", "Exit code 1\nno", false), output("t3", "3 found", true)]
        );
    }

    #[test]
    fn only_is_error_tells_how_it_ended() {
        let usage = json!({ "input_tokens": 2, "cache_creation_input_tokens": 10, "cache_read_input_tokens": 30,
                            "output_tokens": 4 });
        let end = |is_error: bool, result: &str| {
            events(
                json!({ "type": "result", "subtype": "success", "is_error": is_error, "result": result,
                           "usage": usage }),
            )
        };
        let used = Event::Used(Tokens {
            input: 42,
            cached: 30,
            output: 4,
            reasoning: 0,
        });
        assert_eq!(end(false, "Fine."), [used.clone(), Event::Done]);
        assert_eq!(
            end(true, "API Error: 529"),
            [used, Event::Failed("API Error: 529".into())]
        );
        let limit = json!({ "type": "result", "subtype": "error_during_execution", "errors": ["out of turns"] });
        assert_eq!(events(limit)[1], Event::Failed("out of turns".into()));
    }

    #[test]
    fn its_own_errors_are_not_the_models_words() {
        let text = "Failed to authenticate: OAuth session expired and could not be refreshed";
        let mut said = json!({ "type": "assistant", "session_id": "s-1", "error": "authentication_failed",
                               "message": { "model": "<synthetic>", "content": [{ "type": "text", "text": text }] } });
        assert_eq!(events(said.clone()), [Event::Error(text.into())]);
        said.as_object_mut().unwrap().remove("error");
        assert_eq!(events(said), [Event::Error(text.into())]);
        for unknown in [
            json!({ "type": "system", "subtype": "init", "session_id": "s-1" }),
            json!({ "type": "moon_phase" }),
            json!([]),
        ] {
            assert_eq!(events(unknown), []);
        }
    }
}
