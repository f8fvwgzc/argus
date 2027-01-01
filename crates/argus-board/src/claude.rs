//! `claude -p`, Claude Code without its screen: its arguments, and the lines
//! it prints (code.claude.com/docs, "Headless mode" and "Sandboxing"). A
//! message this version does not know is skipped.

use crate::cli::{Dialect, Fence, Start, There, CODE, CODE_SECONDS, GRAPH, MEMORY, THERE_SECONDS};
use crate::events::{error_text, is_thread_id, plain_values, shown_path, step_there, text_of, Event};
use crate::model::Mode;
use crate::permissions;
use crate::visit::closed::any_letter;
use argus_providers::{Heard, Tokens};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The tools a run that changes files has of Claude Code's own. The others, for
/// teams, timers and messages, have no use here and double its prompt.
const WORK_TOOLS: &str = "Bash,Read,Edit,Write,NotebookEdit,Glob,Grep,Skill";
/// The same with a fence, where the skills of the developer and of the folder do not count.
const FENCED_WORK_TOOLS: &str = "Bash,Read,Edit,Write,NotebookEdit,Glob,Grep";
const READ_TOOLS: &str = "Read,Grep,Glob";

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
/// to be asked: what is not allowed here is refused. A run with a fence has
/// [`fenced`] in place of all that.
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
    if let Some(fence) = &start.fence {
        args.extend(fenced(start, fence));
        return args.into_iter().map(OsString::from).collect();
    }
    if let Some(url) = start.graph_url() {
        add("--mcp-config", server(&url));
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
            add("--tools", READ_TOOLS.to_string());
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

/// Argus's server for the graph tools, at `url`.
fn server(url: &str) -> String {
    json!({ "mcpServers": { GRAPH: { "type": "http", "url": url } } }).to_string()
}

/// Both servers of a turn whose code is at another computer. Without `alwaysLoad` the first
/// question could go out before their tools are known, and nothing else reaches the code. An
/// answer can take longer than the minute Claude Code waits for a request by itself.
fn servers_there(there: &There) -> String {
    let server =
        |url: &str, seconds: u64| json!({ "type": "http", "url": url, "timeout": seconds * 1000, "alwaysLoad": true });
    let (code, graph) = (server(&there.code, CODE_SECONDS), server(&there.graph, THERE_SECONDS));
    json!({ "mcpServers": { CODE: code, GRAPH: graph } }).to_string()
}

/// What a run with a fence may do, as tried with Claude Code 2.1.302.
///
/// `--restricted` leaves out all that the developer and the folder set up: settings, rules,
/// memories, skills and hooks. The developer's own settings may allow every file to be read,
/// and what is written to a memory is believed in the next conversation. The tools for files
/// keep to the folders named here then.
///
/// - To read, there is no shell, and nothing of the network. What git keeps is closed: the
///   address of the remote can have a key in it.
/// - To work, all commands run in the sandbox and none is asked about: no network, the home folder closed but for what
///   the work needs, the nearer path wins. An added folder can be written to, so those that
///   are only to be read are closed for writing, and so is what a program would start by
///   itself when somebody opens the copy.
/// - Where the code is at another computer it has none of Claude Code's own tools: its folder
///   is empty, and what it reads and changes goes through the two servers.
fn fenced(start: &Start, fence: &Fence) -> Vec<String> {
    let works = start.mode == Mode::Work;
    let mut args: Vec<String> = ["--restricted", "--strict-mcp-config", "--disable-slash-commands"]
        .map(String::from)
        .into();
    let mut add = |name: &str, value: String| args.extend([name.to_string(), value]);
    let mut allowed = Vec::new();
    if let Some(url) = start.graph_url() {
        match start.there() {
            Some(there) => {
                add("--mcp-config", servers_there(there));
                allowed.push(format!("mcp__{CODE}"));
            }
            None => add("--mcp-config", server(&url)),
        }
        allowed.push(format!("mcp__{GRAPH}"));
        // What a teammate wrote does not become a fact of the developer's, and none of
        // those is told to the others.
        let closed = MEMORY.map(|tool| format!("mcp__{GRAPH}__{tool}"));
        add("--disallowedTools", closed.join(","));
    }
    if works {
        // The sandbox is what holds a command back. Without this Claude Code also refuses
        // what it cannot read through beforehand: a loop, `export`, `sed -i`, a script in
        // the command. Nobody is there to be asked.
        allowed.push("Bash".into());
    }
    if !allowed.is_empty() {
        add("--allowedTools", allowed.join(","));
    }
    for folder in fence.write.iter().chain(&fence.read).filter(|one| **one != start.dir) {
        add("--add-dir", folder.to_string_lossy().into_owned());
    }
    let names: BTreeSet<&str> = fence.closed.named.iter().map(|(_, name)| *name).collect();
    let mut deny: Vec<String> = names.iter().map(|name| format!("Read(//**/{name})")).collect();
    for file in &fence.closed.files {
        deny.push(rule("Read", file));
        if file.is_dir() {
            deny.push(rule("Read", &file.join("**")));
        }
    }
    for folder in [&start.dir].into_iter().chain(&fence.read).chain(&fence.write) {
        // What the project forbids holds here too. Nobody is there to be asked.
        let theirs = permissions::of_project(folder, folder).unwrap_or_default();
        let theirs = ["deny", "ask"].into_iter().filter_map(|key| theirs[key].as_array());
        deny.extend(theirs.flatten().filter_map(Value::as_str).map(String::from));
    }
    let (tools, mode) = match works {
        _ if start.there().is_some() => ("", "dontAsk"),
        true => (FENCED_WORK_TOOLS, "acceptEdits"),
        false => (READ_TOOLS, "dontAsk"),
    };
    let mut settings = json!({ "disableAllHooks": true });
    if works {
        let starts_programs = ["/.claude/**", "/.codex/**", "/.mcp.json", "/.git", "/.git/**"];
        deny.extend(starts_programs.map(|path| format!("Edit(//**{path})")));
        deny.extend(fence.read.iter().map(|folder| rule("Edit", &folder.join("**"))));
        settings["sandbox"] = fenced_sandbox(fence);
    } else {
        deny.push("Read(//**/.git/**)".to_string());
    }
    settings["permissions"] = json!({ "deny": deny });
    add("--tools", tools.to_string());
    add("--permission-mode", mode.to_string());
    add("--settings", settings.to_string());
    args
}

/// The rule for `tool` and one path, where a letter that means something in a rule stands
/// for any letter.
fn rule(tool: &str, path: &Path) -> String {
    let (folder, rest) = match path.ends_with("**") {
        true => (path.parent().unwrap_or(path), "/**"),
        false => (path, ""),
    };
    let folder = any_letter(folder).replace(['(', ')'], "?");
    format!("{tool}(/{folder}{rest})")
}

/// The sandbox of a run with a fence. Paths are written as they are.
fn fenced_sandbox(fence: &Fence) -> Value {
    let Fence {
        read,
        write,
        git,
        closed,
        temp,
        ..
    } = fence;
    let is_unused = |place: &&PathBuf| !closed.open.iter().any(|open| open.starts_with(place));
    let mut only_read: Vec<PathBuf> = git.iter().chain(read).cloned().collect();
    only_read.extend(write.iter().map(|folder| folder.join(".git")));
    only_read.extend(closed.places.iter().filter(is_unused).cloned());
    let secret = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"];
    json!({
        "enabled": true,
        "failIfUnavailable": true,
        "autoAllowBashIfSandboxed": true,
        "allowUnsandboxedCommands": false,
        "filesystem": {
            "denyRead": closed.places.iter().chain(&closed.files).collect::<Vec<_>>(),
            "allowRead": closed.open,
            "allowWrite": temp.iter().collect::<Vec<_>>(),
            "denyWrite": only_read,
        },
        "network": { "strictAllowlist": true, "allowedDomains": [] },
        // The program keeps the key it was given, its commands do not see it.
        "credentials": { "envVars": secret.map(|name| json!({ "name": name, "mode": "deny" })) },
    })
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
        "system" if message["subtype"] == "init" => {
            let servers = message["mcp_servers"].as_array().into_iter().flatten();
            let names: Vec<String> = servers
                .filter_map(|server| server["name"].as_str().map(String::from))
                .collect();
            (!names.is_empty())
                .then_some(Event::Servers(names))
                .into_iter()
                .collect()
        }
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
            let of = |server: &str| tool.strip_prefix("mcp__")?.strip_prefix(server)?.strip_prefix("__");
            if let Some(name) = of(CODE) {
                return step_there(name, input);
            }
            return (of(GRAPH).unwrap_or(tool).to_string(), plain_values(input));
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
    use crate::visit::closed::Closed;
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

    /// A turn of a workspace in `/w t`.
    fn behind_a_fence(mode: Mode) -> Start {
        let mut start = example(ProviderId::Claude, mode, Some("id-1"));
        start.pick.model = "claude-opus-5-5".into();
        start.mcp_url = Some("http://127.0.0.1:1/mcp".into());
        start.fence = Some(Fence {
            graph: "/h/shop".into(),
            read: vec!["/h/shop".into(), "/h/api (old)".into()],
            git: vec!["/h/shop/.git".into()],
            closed: Closed {
                places: vec!["/h".into(), "/disks".into()],
                open: vec!["/h/shop".into(), "/h/.cargo".into()],
                files: vec!["/h/.cargo/[credentials]".into()],
                named: vec![
                    ("/w t".into(), ".env"),
                    ("/w t".into(), "*.p12"),
                    ("/h/shop".into(), ".env"),
                ],
            },
            temp: Some("/h/.argus/t/x".into()),
            ..Fence::default()
        });
        start
    }

    #[test]
    fn a_fence_leaves_only_what_is_named() {
        let mut args = arguments(&behind_a_fence(Mode::Discuss));
        let settings: Value = serde_json::from_str(&args.pop().unwrap()).unwrap();
        let server = r#"{"mcpServers":{"local_graph":{"type":"http","url":"http://127.0.0.1:1/mcp?repo=/h/shop&also=/h/api%20%28old%29&memory=off"}}}"#;
        assert_eq!(
            args.join("|"),
            format!(
                "-p|--output-format|stream-json|--verbose|--model|claude-opus-5-5|--resume|id-1|\
                 --restricted|--strict-mcp-config|--disable-slash-commands|--mcp-config|{server}|\
                 --disallowedTools|mcp__local_graph__recall_memory,mcp__local_graph__retain_memory|--allowedTools|mcp__local_graph|\
                 --add-dir|/h/shop|--add-dir|/h/api (old)|\
                 --tools|Read,Grep,Glob|--permission-mode|dontAsk|--settings"
            )
        );
        assert_eq!(
            settings,
            json!({ "disableAllHooks": true, "permissions": { "deny": [
                "Read(//**/*.p12)", "Read(//**/.env)", "Read(//h/.cargo/?credentials?)", "Read(//**/.git/**)"
            ] } })
        );
        // What the runs of the board are told of the folder's own rules has no place here.
        let command = behind_a_fence(Mode::Discuss).command(None);
        assert!(!command
            .get_envs()
            .any(|(name, value)| name == "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD" && value.is_some()));
    }

    #[test]
    fn a_turn_at_another_computer_has_only_the_two_servers() {
        let mut start = behind_a_fence(Mode::Discuss);
        start.fence = Some(Fence {
            graph: "/w t".into(),
            there: Some(There {
                code: "http://127.0.0.1:1/mcp/there/k/code".into(),
                graph: "http://127.0.0.1:1/mcp/there/k/graph".into(),
            }),
            ..Fence::default()
        });
        let args = arguments(&start);
        let after = |name: &str| args[args.iter().position(|arg| arg == name).unwrap() + 1].clone();
        let server = |name: &str| {
            let seconds = if name == "code" { 1_000 } else { 120 };
            json!({ "type": "http", "url": format!("http://127.0.0.1:1/mcp/there/k/{name}"),
                    "timeout": seconds * 1_000, "alwaysLoad": true })
        };
        assert_eq!(
            serde_json::from_str::<Value>(&after("--mcp-config")).unwrap(),
            json!({ "mcpServers": { "team_code": server("code"), "local_graph": server("graph") } })
        );
        assert!(args.contains(&"--strict-mcp-config".to_string()) && args.contains(&"--restricted".to_string()));
        assert_eq!(after("--allowedTools"), "mcp__team_code,mcp__local_graph");
        assert_eq!(
            after("--disallowedTools"),
            "mcp__local_graph__recall_memory,mcp__local_graph__retain_memory"
        );
        // None of Claude Code's own tools: nothing of this computer is a part of the turn.
        assert_eq!(
            (after("--tools"), after("--permission-mode")),
            (String::new(), "dontAsk".into())
        );
        assert!(!args.contains(&"--add-dir".to_string()));
    }

    #[test]
    fn a_step_at_another_computer_is_told_without_what_it_writes() {
        let step = |tool: &str, input: Value| {
            let (name, args) = step(tool, &input, Path::new("/w"));
            format!("{name}: {args}")
        };
        for (tool, input, said) in [
            (
                "read_file",
                json!({"repo": "web", "path": "src/a.ts", "from": 3}),
                "read_file: web src/a.ts",
            ),
            (
                "search_text",
                json!({"text": "total due", "folder": "src"}),
                "search_code: total due src",
            ),
            ("list_files", json!({"repo": "api"}), "list_files: api"),
            (
                "write_file",
                json!({"path": "b.ts", "text": "a secret plan"}),
                "edit: b.ts",
            ),
            (
                "edit_file",
                json!({"repo": "web", "path": "a.ts", "old": "one", "new": "two"}),
                "edit: web a.ts",
            ),
            ("move_file", json!({"from": "a.ts", "to": "b.ts"}), "edit: a.ts b.ts"),
            ("show_changes", json!({"of": "mine"}), "show_changes: "),
        ] {
            assert_eq!(step(&format!("mcp__team_code__{tool}"), input), said);
        }
        assert_eq!(step("mcp__local_graph__repo_map", json!({"focus": "a"})), "repo_map: a");
    }

    #[test]
    fn work_behind_a_fence_changes_only_the_copies() {
        let mut start = behind_a_fence(Mode::Work);
        start.fence.as_mut().unwrap().write = vec!["/w t".into(), "/w2".into()];
        let mut args = arguments(&start);
        let settings: Value = serde_json::from_str(&args.pop().unwrap()).unwrap();
        assert_eq!(
            args[15..].join("|"),
            "--allowedTools|mcp__local_graph,Bash|--add-dir|/w2|--add-dir|/h/shop|--add-dir|/h/api (old)|\
             --tools|Bash,Read,Edit,Write,NotebookEdit,Glob,Grep|--permission-mode|acceptEdits|--settings"
        );
        assert_eq!(
            settings["permissions"],
            json!({ "deny": [
                "Read(//**/*.p12)", "Read(//**/.env)", "Read(//h/.cargo/?credentials?)",
                "Edit(//**/.claude/**)", "Edit(//**/.codex/**)", "Edit(//**/.mcp.json)", "Edit(//**/.git)",
                "Edit(//**/.git/**)", "Edit(//h/shop/**)", "Edit(//h/api ?old?/**)"
            ] })
        );
        assert_eq!(
            settings["sandbox"],
            json!({
                "enabled": true, "failIfUnavailable": true, "autoAllowBashIfSandboxed": true,
                "allowUnsandboxedCommands": false,
                "filesystem": {
                    "denyRead": ["/h", "/disks", "/h/.cargo/[credentials]"],
                    "allowRead": ["/h/shop", "/h/.cargo"],
                    "allowWrite": ["/h/.argus/t/x"],
                    "denyWrite": ["/h/shop/.git", "/h/shop", "/h/api (old)", "/w t/.git", "/w2/.git", "/disks"],
                },
                "network": { "strictAllowlist": true, "allowedDomains": [] },
                "credentials": { "envVars": [
                    { "name": "ANTHROPIC_API_KEY", "mode": "deny" }, { "name": "ANTHROPIC_AUTH_TOKEN", "mode": "deny" },
                    { "name": "CLAUDE_CODE_OAUTH_TOKEN", "mode": "deny" },
                ] },
            })
        );
        assert!(!args.iter().any(|a| a.contains("dangerously")));
    }

    #[test]
    fn what_a_project_forbids_holds_behind_a_fence_too() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".claude")).unwrap();
        let theirs =
            json!({ "permissions": { "allow": ["Read(//**)"], "deny": ["Read(/plans/**)"], "ask": ["Grep"] } });
        std::fs::write(dir.path().join(".claude/settings.json"), theirs.to_string()).unwrap();
        let mut start = behind_a_fence(Mode::Discuss);
        start.fence.as_mut().unwrap().read = vec![dir.path().into()];
        let settings: Value = serde_json::from_str(arguments(&start).last().unwrap()).unwrap();
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        let plans = format!("Read(/{}/plans/**)", dir.path().display());
        assert_eq!(deny[3..5], [json!(plans), json!("Grep")]);
        assert!(!settings.to_string().contains("allow"));
    }

    #[test]
    fn the_servers_it_started_with_are_told() {
        let init = |servers: Value| {
            events(json!({ "type": "system", "subtype": "init", "session_id": "s-1", "mcp_servers": servers }))
        };
        let servers =
            json!([{ "name": "local_graph", "status": "connected" }, { "name": "mail", "status": "pending" }]);
        assert_eq!(
            init(servers),
            [Event::Servers(vec!["local_graph".into(), "mail".into()])]
        );
        assert_eq!(init(json!([])), []);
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
