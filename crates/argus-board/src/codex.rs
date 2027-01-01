//! `codex exec --json`: its arguments, and the lines it prints
//! (codex-rs/exec/src/exec_events.rs). An event this version does not know is
//! skipped, so a newer Codex still runs.

use crate::cli::{Dialect, Fence, Start, CODE, CODE_SECONDS, GRAPH, MEMORY, THERE_SECONDS};
use crate::events::{error_text, is_thread_id, plain_values, shown_path, step_there, text_of, Event};
use crate::model::Mode;
use crate::visit::closed::{any_letter, is_pattern};
use argus_core::command_line::Own;
use argus_providers::{Heard, Tokens};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::LazyLock;

pub(crate) const DIALECT: Dialect = Dialect {
    args,
    read,
    lost: "no rollout found",
    signed_out: &["Not logged in", "401 Unauthorized", "sign in again"],
    key: "CODEX_API_KEY",
    env: &[],
    counts_thread: true,
};

/// Since this version the level of reasoning has an option of its own, and passing it as a
/// setting is deprecated.
const HAS_EFFORT: (u64, u64) = (0, 180);

/// The name of the permission profile of a run with a fence.
const PROFILE: &str = "argus-team";
/// How much text of closed paths may be patterns: Codex writes each of these some ten times
/// into the command that starts the sandbox of macOS, and none starts that is longer than a
/// megabyte. The sandbox of Linux gets paths.
const PATTERNS_MAX: usize = match cfg!(target_os = "macos") {
    true => 40_000,
    false => 0,
};

/// `codex exec --json -s <sandbox> -C <dir> [--skip-git-repo-check] [-m <model>]
/// [--effort <effort>] [-c mcp_servers.local_graph.url="<url>"]
/// [-c <key>=<value>]... [resume <id>] -`.
///
/// The options stand before `resume`; Codex applies them to the resumed thread
/// (codex-rs/exec/src/lib.rs, `thread_resume_params_from_config`). Where they name
/// neither a model nor a level, a thread that goes on has those it had last (see
/// `start::own_setting`). The graph tools are this daemon's, whether the user connected
/// Codex to it, to another one, or to none; so is the address for the model, unless
/// Codex's settings name one. A run with a fence has [`fenced`] in place of `-s`.
fn args(start: &Start) -> Vec<OsString> {
    let sandbox = match start.mode {
        Mode::Discuss | Mode::Plan => "read-only",
        Mode::Work => "workspace-write",
    };
    let mut args: Vec<OsString> = ["exec", "--json"].map(OsString::from).into();
    if start.fence.is_none() {
        args.extend(["-s".into(), sandbox.into()]);
    }
    args.extend(["-C".into(), start.dir.clone().into()]);
    if !start.git {
        args.push("--skip-git-repo-check".into());
    }
    if !start.pick.model.is_empty() {
        args.extend(["-m".into(), start.pick.model.clone().into()]);
    }
    if !start.pick.effort.is_empty() {
        let effort = &start.pick.effort;
        args.extend(match start.version {
            Some(version) if version >= HAS_EFFORT => ["--effort".into(), effort.into()],
            _ => ["-c".into(), format!("model_reasoning_effort=\"{effort}\"").into()],
        });
    }
    if let Some(fence) = &start.fence {
        args.extend(fenced(start, fence));
    }
    if let Some(url) = start.graph_url() {
        // Nothing in it has to be escaped in a TOML string: the folder is encoded.
        args.extend(["-c".into(), format!("mcp_servers.{GRAPH}.url=\"{url}\"").into()]);
    }
    if let Some(there) = start.there() {
        let mut set = |key: String, value: String| args.extend(["-c".into(), format!("{key}={value}").into()]);
        set(format!("mcp_servers.{CODE}.url"), quoted(&there.code));
        // Codex asks before a tool that changes something, and nobody is there to be asked.
        // Which of them there are is decided by the turn, and by the person over there.
        set(
            format!("mcp_servers.{CODE}.default_tools_approval_mode"),
            quoted("approve"),
        );
        for (server, seconds) in [(CODE, CODE_SECONDS), (GRAPH, THERE_SECONDS)] {
            let mut of = |key: &str, value: String| set(format!("mcp_servers.{server}.{key}"), value);
            of("tool_timeout_sec", seconds.to_string());
            // Codex goes on after a second without a server that has not said what it has, and
            // a computer can be busy for longer. Nothing but these two reaches the code.
            of("required", "true".into());
            // The person can have switched off the one of the graph for the own work.
            of("enabled", "true".into());
            // Else the model reads that there are such servers, and has to look for their tools.
            of("omit_tools_from", format!("[{}]", quoted("deferred")));
        }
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

/// What a run with a fence is started with in place of `-s`, each part tried with Codex
/// 0.180.0: a permission profile of its own, by which files are closed to reading as well,
/// and what shuts the ways around it.
///
/// - A command that the developer's own rules allow would leave the sandbox: they do not
///   count, and nobody is asked for more rights.
/// - The folder is not trusted, whatever its repository is. A copy can bring settings of
///   its own (`.codex/config.toml`), and the tool servers these name start outside the
///   sandbox. The developer's own do not start either, nor do the apps and plugins of the
///   account; nothing is looked up on the web, and no agent starts another one. The
///   `AGENTS.md` of such a folder is not told to the model: the prompt has to name it.
/// - The developer's hooks do not run. One can tell the model what it knows of other work,
///   and one can put a program in front of a command that lies in a closed folder.
/// - Nobody sits beside it. So the model cannot ask in the middle, wait for something or set
///   itself a goal to go on with: what it has to say is its last message.
/// - A command gets the basic variables only.
/// - Codex's own memory tells it nothing, and learns nothing from it.
/// - The model is not told what is closed. Codex would list it twice at the start and once
///   more in each turn of the conversation: thousands of tokens, and the names of the
///   developer's folders, for a teammate to ask for. Its folder and the day go missing with
///   the list, so the prompt has to name what the model needs of them.
/// - Where the code is at another computer it has no shell and none of the tools for files: its
///   folder is empty, and nothing of this computer is a part of the turn.
fn fenced(start: &Start, fence: &Fence) -> Vec<OsString> {
    let mut args = vec!["--ignore-rules".to_string()];
    args.extend(["--web-search", "disabled"].map(String::from));
    if start.thread.is_none() {
        // A thread keeps both, and Codex does not take them with one.
        args.extend(["--no-read-memories", "--no-subagents"].map(String::from));
    }
    let base = match start.mode {
        Mode::Work => ":workspace",
        _ => ":read-only",
    };
    let profile = format!("{{extends={},filesystem={}}}", quoted(base), table(files(fence)));
    let dir = start.dir.to_string_lossy().into_owned();
    let untrusted = table([(dir, "{trust_level=\"untrusted\"}".to_string())]);
    let mut set = |key: &str, value: String| args.extend(["-c".to_string(), format!("{key}={value}")]);
    set("permissions", format!("{{{PROFILE}={profile}}}"));
    set("default_permissions", quoted(PROFILE));
    set("approval_policy", quoted("never"));
    set("projects", untrusted);
    // In one table: a name with a dot in it would be read as two keys.
    let others = fence.servers.iter().filter(|name| *name != GRAPH);
    let others: Vec<_> = others
        .map(|name| (name.clone(), "{enabled=false}".to_string()))
        .collect();
    let has_graph = start.graph_url().is_some() || others.len() < fence.servers.len();
    if !others.is_empty() {
        set("mcp_servers", table(others));
    }
    if has_graph {
        // What a teammate wrote does not become a fact of the developer's, and none of
        // those is told to the others.
        set(
            &format!("mcp_servers.{GRAPH}.disabled_tools"),
            format!("[{}]", MEMORY.map(quoted).join(",")),
        );
    }
    set("shell_environment_policy.inherit", quoted("core"));
    for off in [
        "features.apps",
        "features.plugins",
        "features.hooks",
        "features.goals",
        "features.multi_agent",
        "features.sleep_tool",
        "features.image_generation",
        "tools.experimental_request_user_input.enabled",
        "memories.generate_memories",
        "skills.include_instructions",
        "include_permissions_instructions",
        "include_environment_context",
    ] {
        set(off, "false".to_string());
    }
    if start.there().is_some() {
        for off in ["features.shell_tool", "features.unified_exec", "features.view_image"] {
            set(off, "false".to_string());
        }
        // `apply_patch` is always there, and says that it edits files. It would be refused, and
        // the model could take that for the end of its rights. This keeps Codex's own tools out
        // of the scripts by which its newer models call every tool.
        set(
            "features.code_mode",
            format!("{{excluded_tool_namespaces=[{}]}}", quoted("functions")),
        );
    }
    args.into_iter().map(OsString::from).collect()
}

/// The files of the profile: each path with what a command may do there. Of two that name a
/// file, the nearer path wins, and a pattern wins over a path. What is not named here can be
/// read.
fn files(fence: &Fence) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    let mut set = |path: String, may: &str| files.insert(path, quoted(may));
    let text = |path: &Path| path.to_string_lossy().into_owned();
    for git in &fence.git {
        set(text(git), "read");
    }
    // The compilers and git of the system keep a file there, whatever a run may change.
    for folder in fence.temp.iter().chain(&fence.write) {
        set(text(folder), "write");
    }
    for folder in &fence.write {
        set(text(&folder.join(".git")), "read");
    }
    // Every command of the run waits for the sandbox to read all of these. Two hundred paths
    // double the time that a small command takes; as patterns nobody notices them.
    let mut room = PATTERNS_MAX;
    for path in &fence.entries {
        // The entry, and what is in it.
        let pattern = format!("{}{{,/**}}", any_letter(path));
        let fits = pattern.len() <= room;
        if fits {
            room -= pattern.len();
        }
        // Codex takes some paths for a pattern anyway.
        match fits || is_pattern(path) {
            true => set(pattern, "deny"),
            false => set(text(path), "deny"),
        };
    }
    for (folder, name) in &fence.closed.named {
        set(format!("{}/**/{name}", any_letter(folder)), "deny");
    }
    files
}

/// A table of TOML on one line; the values are TOML already.
fn table(rows: impl IntoIterator<Item = (String, String)>) -> String {
    let rows = rows.into_iter().map(|(key, value)| format!("{}={value}", quoted(&key)));
    format!("{{{}}}", rows.collect::<Vec<_>>().join(","))
}

/// `text` as a string of TOML, which writes one as JSON does but for one letter.
fn quoted(text: &str) -> String {
    Value::from(text).to_string().replace('\u{7f}', "\\u007f")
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
        // Of an item that changes between its start and its end, only the list of steps counts.
        "item.updated" => todo(&event["item"]).into_iter().collect(),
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
            ("shell".to_string(), inner_command(&text("command")), output)
        }
        "file_change" => ("edit".to_string(), changed_files(&item["changes"], dir), String::new()),
        "mcp_tool_call" => {
            let output = match item["error"]["message"].as_str() {
                Some(error) => error.to_string(),
                None => text_of(&item["result"]["content"]),
            };
            let (name, args) = match item["server"] == CODE {
                true => step_there(&text("tool"), &item["arguments"]),
                false => (text("tool"), plain_values(&item["arguments"])),
            };
            (name, args, output)
        }
        "web_search" => ("web_search".to_string(), text("query"), String::new()),
        // What the model does with other agents.
        "collab_tool_call" => (text("tool"), text("prompt"), String::new()),
        "error" if complete => return warning(&text("message")),
        "todo_list" => return todo(item),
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

/// The list of steps the model keeps with its plan tool: an item
/// `{"type":"todo_list","items":[{"text":…,"completed":…}]}` in an `item.started`, an
/// `item.updated` or an `item.completed`. The program of Codex 0.180.0 has these names in
/// its table of exec events. No recorded run with such an item was at hand, so the three
/// events are read alike, and what does not have this shape is skipped. The model decides
/// whether it keeps a list at all.
fn todo(item: &Value) -> Option<Event> {
    let steps = item["items"].as_array().filter(|_| item["type"] == "todo_list")?;
    let done = steps.iter().map(|step| step["completed"] == true);
    Some(Event::Todo(done.collect()))
}

/// What Codex says beside its steps: that another model answers, that only a part of an
/// AGENTS.md was read. That a setting is out of date, its terminal says, that this run has
/// another model than the last one is what somebody chose here, and that nobody is asked is
/// what Argus sets, not the person whose company forbids it.
fn warning(message: &str) -> Option<Event> {
    const NO_NEWS: [&str; 3] = [
        "deprecated",
        "This session was recorded with model",
        "Configured value for `approval_policy` is disallowed by requirements",
    ];
    let is_news = !message.trim().is_empty() && !NO_NEWS.iter().any(|known| message.contains(known));
    is_news.then(|| Event::Warned(message.to_string()))
}

/// `cargo test` of `/bin/zsh -lc 'cargo test'`: Codex runs each command in the user's
/// shell, and Argus's hook puts `argus wrap` in front of some.
fn inner_command(command: &str) -> String {
    static OWN: LazyLock<Own> = LazyLock::new(Own::of_this_program);
    OWN.line(command)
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
    use crate::cli::{example, There};
    use crate::visit::closed::Closed;
    use argus_providers::ProviderId;
    use serde_json::json;
    use std::path::PathBuf;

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
        start.mcp_url = None;
        for (version, effort) in [
            ((0, 179), "-c|model_reasoning_effort=\"high\""),
            ((0, 180), "--effort|high"),
            ((1, 0), "--effort|high"),
        ] {
            start.version = Some(version);
            assert_eq!(
                arguments(&start),
                format!("exec|--json|-s|workspace-write|-C|/w t|-m|gpt-6-luna|{effort}|resume|id-1|-")
            );
        }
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

    /// A turn of a workspace in `/w t`.
    fn behind_a_fence(mode: Mode, thread: Option<&str>) -> Start {
        let mut start = example(ProviderId::Codex, mode, thread);
        start.version = Some((0, 180));
        start.mcp_url = Some("http://127.0.0.1:1/mcp".into());
        start.fence = Some(Fence {
            graph: "/h/shop".into(),
            read: vec!["/h/shop".into()],
            git: vec!["/h/shop/.git".into()],
            closed: Closed {
                named: vec![("/w t".into(), ".env"), ("/h/[old] shop".into(), "*.p12")],
                ..Closed::default()
            },
            entries: ["/h/.ssh", "/h/[x] *", "/h/a \"b\"\\c {d} é"].map(PathBuf::from).into(),
            temp: Some("/T".into()),
            servers: ["do.t", GRAPH, "mail"].map(String::from).into(),
            ..Fence::default()
        });
        start
    }

    /// The arguments behind every fence, from the servers on.
    const SHUT: &str = "-c|mcp_servers={\"do.t\"={enabled=false},\"mail\"={enabled=false}}|\
                        -c|mcp_servers.local_graph.disabled_tools=[\"recall_memory\",\"retain_memory\"]|\
                        -c|shell_environment_policy.inherit=\"core\"|\
                        -c|features.apps=false|-c|features.plugins=false|-c|features.hooks=false|\
                        -c|features.goals=false|-c|features.multi_agent=false|-c|features.sleep_tool=false|\
                        -c|features.image_generation=false|\
                        -c|tools.experimental_request_user_input.enabled=false|-c|memories.generate_memories=false|\
                        -c|skills.include_instructions=false|-c|include_permissions_instructions=false|\
                        -c|include_environment_context=false|\
                        -c|mcp_servers.local_graph.url=\"http://127.0.0.1:1/mcp?repo=/h/shop&memory=off\"";

    #[test]
    fn a_fence_takes_the_place_of_the_sandbox() {
        let (ssh, odd) = match PATTERNS_MAX {
            0 => ("/h/.ssh", "/h/a \\\"b\\\"\\\\c {d} é"),
            _ => ("/h/.ssh{,/**}", "/h/a ?b??c ?d? é{,/**}"),
        };
        let closed = format!(
            "\"{ssh}\"=\"deny\",\"/h/?old? shop/**/*.p12\"=\"deny\",\"/h/?x? ?{{,/**}}\"=\"deny\",\
             \"{odd}\"=\"deny\",\"/h/shop/.git\"=\"read\",\"/w t/**/.env\"=\"deny\""
        );
        assert_eq!(
            arguments(&behind_a_fence(Mode::Discuss, None)),
            format!(
                "exec|--json|-C|/w t|--ignore-rules|--web-search|disabled|--no-read-memories|--no-subagents|\
                 -c|permissions={{argus-team={{extends=\":read-only\",filesystem={{\"/T\"=\"write\",{closed}}}}}}}|\
                 -c|default_permissions=\"argus-team\"|-c|approval_policy=\"never\"|\
                 -c|projects={{\"/w t\"={{trust_level=\"untrusted\"}}}}|{SHUT}|-"
            )
        );
        let mut start = behind_a_fence(Mode::Work, Some("id-1"));
        start.fence.as_mut().unwrap().write = vec!["/w t".into(), "/w2".into()];
        assert_eq!(
            arguments(&start),
            format!(
                "exec|--json|-C|/w t|--ignore-rules|--web-search|disabled|\
                 -c|permissions={{argus-team={{extends=\":workspace\",filesystem={{\"/T\"=\"write\",{},\
                 \"/w t\"=\"write\",\"/w t/**/.env\"=\"deny\",\"/w t/.git\"=\"read\",\
                 \"/w2\"=\"write\",\"/w2/.git\"=\"read\"}}}}}}|\
                 -c|default_permissions=\"argus-team\"|-c|approval_policy=\"never\"|\
                 -c|projects={{\"/w t\"={{trust_level=\"untrusted\"}}}}|{}|resume|id-1|-",
                closed.trim_end_matches(",\"/w t/**/.env\"=\"deny\""),
                SHUT.replace("&memory", "&also=/w%20t&also=/w2&memory")
            )
        );
    }

    #[test]
    fn a_turn_at_another_computer_has_the_two_servers_and_no_shell() {
        let mut start = behind_a_fence(Mode::Discuss, Some("id-1"));
        start.fence.as_mut().unwrap().there = Some(There {
            code: "http://127.0.0.1:1/mcp/there/k/code".into(),
            graph: "http://127.0.0.1:1/mcp/there/k/graph".into(),
        });
        let args = arguments(&start);
        assert!(args.contains("{argus-team={extends=\":read-only\""));
        assert!(args.contains(
            "|-c|features.shell_tool=false|-c|features.unified_exec=false|-c|features.view_image=false|\
                                 -c|features.code_mode={excluded_tool_namespaces=[\"functions\"]}|"
        ));
        assert!(args.contains("|-c|mcp_servers.local_graph.disabled_tools=[\"recall_memory\",\"retain_memory\"]|"));
        assert!(args.contains("|-c|mcp_servers={\"do.t\"={enabled=false},\"mail\"={enabled=false}}|"));
        let end = "-c|mcp_servers.local_graph.url=\"http://127.0.0.1:1/mcp/there/k/graph\"|\
                   -c|mcp_servers.team_code.url=\"http://127.0.0.1:1/mcp/there/k/code\"|\
                   -c|mcp_servers.team_code.default_tools_approval_mode=\"approve\"|\
                   -c|mcp_servers.team_code.tool_timeout_sec=1000|-c|mcp_servers.team_code.required=true|-c|mcp_servers.team_code.enabled=true|\
                   -c|mcp_servers.team_code.omit_tools_from=[\"deferred\"]|\
                   -c|mcp_servers.local_graph.tool_timeout_sec=120|-c|mcp_servers.local_graph.required=true|\
                   -c|mcp_servers.local_graph.enabled=true|\
                   -c|mcp_servers.local_graph.omit_tools_from=[\"deferred\"]|\
                   resume|id-1|-";
        assert!(args.ends_with(end), "{args}");
        // A turn here has none of it.
        let here = arguments(&behind_a_fence(Mode::Discuss, None));
        for no in [
            "team_code",
            "shell_tool",
            "tool_timeout",
            "required",
            "omit_tools",
            "code_mode",
            "view_image",
        ] {
            assert!(!here.contains(no), "{no}");
        }
    }

    #[test]
    fn what_has_no_room_as_a_pattern_is_closed_as_a_path() {
        let entries: Vec<PathBuf> = (0..900).map(|n| format!("/h/{n:0>60}").into()).collect();
        let closed = files(&Fence {
            entries: entries.clone(),
            ..Fence::default()
        });
        assert_eq!(closed.len(), entries.len());
        let (patterns, paths): (Vec<&String>, Vec<&String>) = closed.keys().partition(|path| path.ends_with('}'));
        let size: usize = patterns.iter().map(|pattern| pattern.len()).sum();
        assert!(size <= PATTERNS_MAX && size + 70 > PATTERNS_MAX, "{size}");
        assert!(paths.iter().all(|path| entries.contains(&PathBuf::from(path))));
        assert!(closed.values().all(|may| may == "\"deny\""));
    }

    #[test]
    fn a_fence_can_be_read_as_toml() {
        let mut start = behind_a_fence(Mode::Discuss, None);
        start.dir = "/w \"t\"\\\u{7f}é".into();
        start.options = vec![("model_auto_compact_token_limit".into(), json!(150_000))];
        let args: Vec<String> = args(&start).into_iter().map(|a| a.into_string().unwrap()).collect();
        let settings = args.windows(2).filter(|two| two[0] == "-c");
        let settings: Vec<toml::Table> = settings.map(|two| two[1].parse().unwrap()).collect();
        assert_eq!(settings.len(), 21);
        let files = settings[0]["permissions"]["argus-team"]["filesystem"]
            .as_table()
            .unwrap();
        assert_eq!(files["/h/shop/.git"].as_str(), Some("read"));
        assert_eq!(files["/h/?old? shop/**/*.p12"].as_str(), Some("deny"));
        let trust = &settings[3]["projects"][start.dir.to_str().unwrap()]["trust_level"];
        assert_eq!(trust.as_str(), Some("untrusted"));
    }

    #[test]
    fn only_a_server_that_is_there_loses_a_tool() {
        let mut start = behind_a_fence(Mode::Discuss, None);
        let set = |start: &Start| {
            let args = arguments(start);
            let has = |what: &str| args.contains(what);
            (has("mcp_servers={"), has("disabled_tools"), has("local_graph.url"))
        };
        // Codex's own settings name the graph tools, as a program or at an address.
        start.mcp_url = None;
        assert_eq!(set(&start), (true, true, false));
        start.fence.as_mut().unwrap().servers = vec!["mail".into()];
        assert_eq!(set(&start), (true, false, false));
        start.fence.as_mut().unwrap().servers = vec![GRAPH.into()];
        assert_eq!(set(&start), (false, true, false));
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
        let other = "model rerouted: gpt-6.2-sol -> gpt-5.2 (HighRiskCyberActivity)";
        let warned = json!({ "type": "item.completed", "item": { "id": "i", "type": "error", "message": other } });
        assert_eq!(one(warned), Event::Warned(other.into()), "no reason for a failure");
        let steps = json!([{ "text": "Keep the entry", "completed": true }, { "text": "Test it", "completed": false },
                           { "text": "Say so" }]);
        for kind in ["item.started", "item.updated", "item.completed"] {
            let list = json!({ "type": kind, "item": { "id": "item_3", "type": "todo_list", "items": steps } });
            assert_eq!(one(list), Event::Todo(vec![true, false, false]), "{kind}");
        }
        for unknown in [
            json!({ "type": "item.updated", "item": { "id": "i", "type": "command_execution", "command": "ls" } }),
            json!({ "type": "item.updated", "item": { "id": "i", "type": "todo_list", "items": "none" } }),
            json!({ "type": "thread.started", "thread_id": "--last" }),
            json!({ "type": "sub_agent.paused", "item": 3 }),
            json!({ "type": "item.completed", "item": { "type": "hologram" } }),
            json!({ "type": "item.started", "item": { "type": "agent_message", "text": "half" } }),
            json!({ "type": "item.completed", "item": { "type": "error", "message": " " } }),
            json!({ "type": "item.completed", "item": { "type": "error", "severity": "warning",
                    "message": "`[features].multi_agent` is deprecated." } }),
            json!({ "type": "item.completed", "item": { "type": "error", "severity": "warning",
                    "message": "This session was recorded with model `a` but is resuming with `b`. Consider \
                                switching back to `a` as it may affect Codex performance." } }),
            json!({ "type": "item.completed", "item": { "type": "error", "severity": "warning",
                    "message": "Configured value for `approval_policy` is disallowed by requirements; falling back \
                                to required value OnRequest." } }),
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
        assert_eq!(begun("/bin/bash -lc \"ls\nwc\"").1, "ls\nwc");
        // This test program stands for the one whose hook wraps commands.
        let wrapper = argus_core::command_line::joined(&[std::env::current_exe().unwrap().to_str().unwrap()]);
        let line = format!("cd app && {wrapper} wrap --nested --look 25000 pytest -v");
        let joined = argus_core::command_line::joined(&["/bin/zsh", "-lc", &line]);
        assert_eq!(begun(&joined).1, "cd app && pytest -v");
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
        // What is written into a file at another computer is no part of the row.
        let there = json!({ "server": "team_code", "tool": "edit_file", "status": "completed",
                            "arguments": { "repo": "web", "path": "a.ts", "old": "one", "new": "two" },
                            "result": { "content": [{ "type": "text", "text": "Changed." }] } });
        assert_eq!(
            call(there),
            ("edit".into(), "web a.ts".into(), Some("Changed.".into()), true)
        );
        let refused = json!({ "result": null, "error": { "message": "no graph" }, "status": "failed" });
        assert_eq!(call(refused).2.as_deref(), Some("no graph"));
        let agent = json!({ "type": "collab_tool_call", "tool": "spawn_agent", "sender_thread_id": "t",
                            "receiver_thread_ids": [], "prompt": "Look around", "agents_states": {},
                            "status": "in_progress" });
        assert_eq!(
            step("item.started", agent),
            ("spawn_agent".into(), "Look around".into(), None, true)
        );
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
