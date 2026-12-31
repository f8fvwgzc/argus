//! Turns of an agent for a team's workspace, with programs that stand in for the CLIs: how
//! they are started, what they can reach, and what comes back.

mod common;

use argus_board::{Board, Host, Item, Kind, There, Unfit, Visit, VisitEnd, Visited};
use argus_providers::{ProviderId, Tokens, Use};
use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PROMPT: &str = "Argus workspace turn: answer.\n\nWhy is the price wrong?";

/// Answers in the thread it is given, or in `thread-1`.
const TOKENS: &str = r#"
echo '{"type":"thread.started","thread_id":"thread-1"}'
echo '{"type":"turn.started"}'
echo '{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"Let me look."}}'
echo '{"type":"item.started","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc '"'cargo test'"'"}}'
echo '{"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc '"'cargo test'"'","aggregated_output":"1 passed","exit_code":0,"status":"completed"}}'
echo '{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"The rule is in a.rs."}}'
echo '{"type":"turn.completed","usage":{"input_tokens":90,"cached_input_tokens":50,"output_tokens":7,"reasoning_output_tokens":2}}'
"#;

/// A computer with a home folder: the repositories `cart-demo` and `pay-demo` in it, files of
/// the user's beside them, and one copy of `cart-demo` where Argus keeps copies.
struct Desk {
    b: Bench,
    home: PathBuf,
    cart: PathBuf,
    pay: PathBuf,
    copy: PathBuf,
}

impl Desk {
    fn new() -> Desk {
        let b = Bench::new();
        b.codex_is("0.180.0");
        b.behave(TOKENS);
        let home = b.host.dir.join("home");
        for (file, text) in [
            (".ssh/id_ed25519", "key"),
            (".zshrc", "export SECRET=1"),
            (".cargo/bin/cargo", ""),
            (".cargo/credentials.toml", "key"),
            ("Documents/taxes.pdf", ""),
            ("Documents/cart-demo/a.rs", "fn a() {}\n"),
            ("Documents/cart-demo/.gitignore", "live.pem\n"),
            ("Documents/pay-demo/b.rs", "fn b() {}\n"),
        ] {
            std::fs::create_dir_all(home.join(file).parent().unwrap()).unwrap();
            std::fs::write(home.join(file), text).unwrap();
        }
        let (cart, pay) = (home.join("Documents/cart-demo"), home.join("Documents/pay-demo"));
        for repo in [&cart, &pay] {
            git(repo, &["init", "-q", "-b", "main"]);
            git(repo, &["add", "."]);
            git(repo, &["commit", "-q", "-m", "Begin"]);
        }
        std::fs::write(cart.join("live.pem"), "key").unwrap();
        let data = b.host.data_dir();
        let copy = data.join("worktrees/cart-demo/login");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        git(&cart, &["worktree", "add", "-q", "-b", "login", copy.to_str().unwrap()]);
        std::fs::create_dir_all(data.join("worktrees/cart-demo/other")).unwrap();
        std::fs::write(data.join("argus.lbug"), "x").unwrap();
        std::fs::create_dir(b.host.codex_home()).unwrap();
        Desk {
            b,
            home,
            cart,
            pay,
            copy,
        }
    }

    /// A turn that reads in `cart-demo`.
    fn reads(&self, id: &str, provider: ProviderId) -> Visit {
        Visit {
            id: id.into(),
            pick: Use {
                provider,
                model: String::new(),
                effort: String::new(),
            },
            cli: self.b.host.providers().cli(provider).unwrap(),
            folder: self.cart.clone(),
            graph: self.cart.clone(),
            read: vec![self.pay.clone()],
            write: Vec::new(),
            closed: Vec::new(),
            there: None,
            thread: None,
            prompt: PROMPT.into(),
            limit: Duration::from_secs(60),
        }
    }

    /// A turn whose code is at another computer: here it has an empty folder.
    fn at_another(&self, id: &str, provider: ProviderId) -> Visit {
        let empty = self.b.host.data_dir().join("talk/w_1");
        std::fs::create_dir_all(&empty).unwrap();
        Visit {
            folder: empty.clone(),
            graph: empty,
            read: Vec::new(),
            there: Some(There {
                code: "http://127.0.0.1:1/mcp/there/k/code".into(),
                graph: "http://127.0.0.1:1/mcp/there/k/graph".into(),
            }),
            ..self.reads(id, provider)
        }
    }

    /// A turn that works in the copy.
    fn works(&self, id: &str, provider: ProviderId) -> Visit {
        Visit {
            folder: self.copy.clone(),
            graph: self.copy.clone(),
            read: Vec::new(),
            write: vec![self.copy.clone()],
            ..self.reads(id, provider)
        }
    }

    fn visit(&self, visit: Visit) -> Visited {
        self.b.board.visit(&*self.b.host, visit, &mut |_| {})
    }

    /// The program of a turn, once it runs.
    fn runs(&self, call: usize) -> Called {
        self.b.called(call)
    }

    /// What a turn could reach by the call `n` of Codex: `path=may`, for the paths in the
    /// folder of this test, and each closed one without the pattern for what is in it.
    fn files(&self, n: usize) -> Vec<String> {
        let args = self.b.called(n).args;
        let profile = args.iter().find_map(|arg| arg.strip_prefix("permissions=")).unwrap();
        let profile: toml::Table = format!("x={profile}").parse().unwrap();
        let files = profile["x"]["argus-team"]["filesystem"].as_table().unwrap();
        let own = format!("{}/", self.b.host.dir.display());
        let row = |(path, may): (&String, &toml::Value)| {
            let path = path.strip_prefix(&own)?.trim_end_matches("{,/**}");
            Some(format!("{path}={}", may.as_str().unwrap()))
        };
        files.iter().filter_map(row).collect()
    }
}

/// The variables the call `n` was started with.
fn variables(b: &Bench, n: usize) -> Vec<String> {
    let file = b.host.dir.join(format!("bin/calls/{n}/env"));
    let text = until("the variables are written", || std::fs::read_to_string(&file).ok());
    text.lines().map(String::from).collect()
}

/// `script` with its variables written down first.
fn with_variables(script: &str) -> String {
    format!("env > \"$call/env.new\" && mv \"$call/env.new\" \"$call/env\"\n{script}")
}

/// The rows as `kind: text`, as the board shows them.
fn rows(items: &[Item]) -> Vec<String> {
    let word = |v: &Value| v.as_str().unwrap_or("").to_string();
    let line = |item: &Item| {
        let item = serde_json::to_value(item).unwrap();
        let words = ["tool", "args", "text", "output"].map(|key| word(&item[key]));
        let words = words.iter().filter(|word| !word.is_empty()).cloned();
        format!("{}: {}", word(&item["kind"]), words.collect::<Vec<_>>().join(" "))
    };
    items.iter().map(line).collect()
}

#[test]
fn a_turn_that_reads_gives_back_what_was_said_and_done() {
    let desk = Desk::new();
    let seen = Mutex::new(Vec::<(i64, bool)>::new());
    let visited = desk
        .b
        .board
        .visit(&*desk.b.host, desk.reads("v1", ProviderId::Codex), &mut |item| {
            seen.lock().unwrap().push((item.seq, item.running));
        });
    assert_eq!(visited.end, VisitEnd::Answered);
    assert_eq!(visited.answer.as_deref(), Some("The rule is in a.rs."));
    assert_eq!(visited.why, None);
    assert_eq!(visited.thread.as_deref(), Some("thread-1"));
    assert!(!visited.thread_lost && !visited.busy);
    let tokens = Tokens {
        input: 90,
        cached: 50,
        output: 7,
        reasoning: 2,
    };
    assert_eq!(visited.tokens, Some(tokens));
    assert_eq!(
        rows(&visited.items),
        [
            "run: discuss",
            "assistant: Let me look.",
            "tool: shell cargo test 1 passed",
            "assistant: The rule is in a.rs.",
        ]
    );
    let run = serde_json::to_value(&visited.items[0]).unwrap();
    assert_eq!(
        (&run["provider"], &run["use"]["provider"]),
        (&json!("Codex"), &json!("codex"))
    );
    assert_eq!(
        (&run["ok"], &run["running"], &run["tokens"]["input"]),
        (&json!(true), &json!(false), &json!(90))
    );
    assert_eq!(visited.items[0].kind, Kind::Run);

    // The run was seen when it began and when it ended, and the command as it went on.
    let seen = seen.into_inner().unwrap();
    assert_eq!((seen[0], *seen.last().unwrap()), ((1, true), (1, false)));
    let command: Vec<bool> = seen
        .iter()
        .filter(|(seq, _)| *seq == 3)
        .map(|(_, runs)| *runs)
        .collect();
    assert_eq!(command, [true, false]);

    // Nothing of it is on the board, and its place is free again.
    assert_eq!(desk.b.get("board")["issues"], json!([]));
    assert_eq!(desk.b.board.visits(), 0);
    let called = desk.runs(1);
    assert_eq!((called.name.as_str(), called.stdin.as_str()), ("codex", PROMPT));
    assert_eq!(called.cwd, desk.cart);
}

#[test]
fn codex_is_started_with_exactly_this_to_read() {
    let desk = Desk::new();
    let config = "[mcp_servers.\"do.t\"]\ncommand = \"x\"\n[mcp_servers.mail]\nurl = \"y\"\n";
    let codex_home = desk.b.host.codex_home();
    std::fs::write(codex_home.join("config.toml"), config).unwrap();
    *desk.b.host.codex_options.lock().unwrap() = vec![("openai_base_url".into(), json!("http://127.0.0.1:1/v1"))];
    assert_eq!(desk.visit(desk.reads("v1", ProviderId::Codex)).end, VisitEnd::Answered);
    let cart = desk.cart.display();
    let expected = [
        "exec",
        "--json",
        "-C",
        &cart.to_string(),
        "--ignore-rules",
        "--web-search",
        "disabled",
        "--no-read-memories",
        "--no-subagents",
        "-c",
        "permissions",
        "-c",
        "default_permissions=\"argus-team\"",
        "-c",
        "approval_policy=\"never\"",
        "-c",
        &format!("projects={{\"{cart}\"={{trust_level=\"untrusted\"}}}}"),
        "-c",
        "mcp_servers={\"do.t\"={enabled=false},\"mail\"={enabled=false}}",
        "-c",
        "mcp_servers.local_graph.disabled_tools=[\"recall_memory\",\"retain_memory\"]",
        "-c",
        "shell_environment_policy.inherit=\"core\"",
        "-c",
        "features.apps=false",
        "-c",
        "features.plugins=false",
        "-c",
        "features.hooks=false",
        "-c",
        "features.goals=false",
        "-c",
        "features.multi_agent=false",
        "-c",
        "features.sleep_tool=false",
        "-c",
        "features.image_generation=false",
        "-c",
        "tools.experimental_request_user_input.enabled=false",
        "-c",
        "memories.generate_memories=false",
        "-c",
        "skills.include_instructions=false",
        "-c",
        "include_permissions_instructions=false",
        "-c",
        "include_environment_context=false",
        "-c",
        &format!(
            "mcp_servers.local_graph.url=\"http://127.0.0.1:1/mcp?repo={cart}&also={}&memory=off\"",
            desk.pay.display()
        ),
        "-c",
        "openai_base_url=\"http://127.0.0.1:1/v1\"",
        "-",
    ]
    .map(String::from);
    let mut args = desk.runs(1).args;
    assert!(args[10].starts_with("permissions={argus-team={extends=\":read-only\",filesystem={\""));
    // The files are looked at in the next test.
    args[10] = "permissions".into();
    assert_eq!(args, expected);
}

#[test]
fn a_reading_turn_reaches_its_repositories_and_the_tools() {
    let desk = Desk::new();
    let plans = desk.pay.join("plans");
    std::fs::create_dir(&plans).unwrap();
    let mut visit = desk.reads("v1", ProviderId::Codex);
    visit.closed = vec![plans, desk.pay.join("later")];
    assert_eq!(desk.visit(visit).end, VisitEnd::Answered);
    let mut files = desk.files(1);
    // Another program can make this one while the turn runs.
    let later = "home/Documents/pay-demo/later=deny";
    assert_eq!(files.iter().any(|file| file == later), cfg!(target_os = "macos"));
    files.retain(|file| file != later);
    let by_name = |file: &&String| file.contains("/**/");
    let (named, exact): (Vec<&String>, Vec<&String>) = files.iter().partition(by_name);
    assert_eq!(
        exact,
        [
            "codex-home/.credentials.json=deny",
            "codex-home/auth.json=deny",
            "codex-home=deny",
            "data=deny",
            "home/.cargo/credentials.toml=deny",
            "home/.ssh=deny",
            "home/.zshrc=deny",
            "home/Documents/cart-demo/.git=read",
            "home/Documents/cart-demo/live.pem=deny",
            "home/Documents/pay-demo/.git=read",
            "home/Documents/pay-demo/plans=deny",
            "home/Documents/taxes.pdf=deny",
        ]
    );
    assert_eq!(named.len(), 28, "the same names in both");
    assert!(named.contains(&&"home/Documents/pay-demo/**/.env=deny".to_string()));
    assert!(!files.iter().any(|file| file.ends_with("=write")));
}

/// What Argus keeps of the output of other conversations, and its copies of what git knows of
/// a repository, lie in the temporary folder, which a turn can write to.
#[test]
fn what_argus_keeps_in_the_temporary_folder_is_closed() {
    let desk = Desk::new();
    let scratch = argus_core::process::scratch_dir().canonicalize().unwrap();
    let kept = Path::new("/tmp").canonicalize().unwrap();
    let kept = kept.join(scratch.file_name().unwrap());
    assert_eq!(desk.visit(desk.reads("v1", ProviderId::Codex)).end, VisitEnd::Answered);
    let profile = desk.runs(1).args[10].clone();
    desk.b.claude_does("");
    desk.visit(desk.works("v2", ProviderId::Claude));
    let (_, settings) = claude_settings(&desk.runs(2));
    let closed = settings["sandbox"]["filesystem"]["denyRead"].as_array().unwrap();
    for folder in [scratch, kept] {
        let folder = folder.display().to_string();
        assert!(
            profile.contains(&format!("\"{folder}{{,/**}}\"=\"deny\"")),
            "{folder}: {profile}"
        );
        assert!(closed.contains(&json!(folder)), "{folder}: {closed:?}");
    }
}

#[test]
fn the_graph_tools_are_told_of_each_folder_of_a_turn() {
    let desk = Desk::new();
    let mut visit = desk.works("v1", ProviderId::Codex);
    visit.read = vec![desk.pay.clone(), desk.copy.clone()];
    assert_eq!(desk.visit(visit).end, VisitEnd::Answered);
    let (copy, pay) = (desk.copy.display(), desk.pay.display());
    let address = format!("mcp_servers.local_graph.url=\"http://127.0.0.1:1/mcp?repo={copy}&also={pay}&memory=off\"");
    let args = desk.runs(1).args;
    assert!(args.contains(&address), "{args:?}");
}

#[test]
fn a_turn_at_another_computer_has_nothing_of_this_one() {
    let desk = Desk::new();
    assert_eq!(
        desk.visit(desk.at_another("v1", ProviderId::Codex)).end,
        VisitEnd::Answered
    );
    let args = desk.runs(1).args;
    assert_eq!(args.iter().filter(|arg| arg.contains("/mcp/there/k/")).count(), 2);
    assert!(!args.iter().any(|arg| arg.contains("/mcp?repo=")));
    // Everything beside the empty folder is closed, the repositories too.
    let files = desk.files(1);
    for closed in ["home/Documents=deny", "home/.ssh=deny"] {
        assert!(files.iter().any(|file| file == closed), "{closed}: {files:?}");
    }
    assert!(!files.iter().any(|file| file.ends_with("=write")));
    // It has folders of this computer, or none: never both.
    let mut both = desk.at_another("v2", ProviderId::Codex);
    both.read = vec![desk.pay.clone()];
    assert_eq!(desk.visit(both).end, VisitEnd::NotStarted);
}

#[test]
fn a_server_of_the_users_settings_does_not_take_the_place_of_the_one_over_there() {
    let desk = Desk::new();
    let settings = desk.b.host.codex_home().join("config.toml");
    std::fs::write(&settings, "[mcp_servers.team_code]\ncommand = \"x\"\n").unwrap();
    let visited = desk.visit(desk.at_another("v1", ProviderId::Codex));
    assert_eq!(visited.end, VisitEnd::NotStarted);
    assert!(visited.why.unwrap().contains("a tool server `team_code` of their own"));
    // It is in nobody's way in a turn here.
    assert_eq!(desk.visit(desk.reads("v2", ProviderId::Codex)).end, VisitEnd::Answered);
}

#[test]
fn claude_starts_the_two_servers_of_a_turn_at_another_computer_and_no_other() {
    let desk = Desk::new();
    let says = |servers: &str| {
        format!(
            r#"
echo '{{"type":"system","subtype":"init","session_id":"0199a213-81c0-7800-8aa1-bbab2a035a53","mcp_servers":[{servers}]}}'
sleep 1
echo '{{"type":"assistant","session_id":"0199a213-81c0-7800-8aa1-bbab2a035a53","message":{{"content":[{{"type":"text","text":"It is in a.ts."}}]}}}}'
echo '{{"type":"result","subtype":"success","is_error":false,"result":"It is in a.ts.","usage":{{}}}}'
"#
        )
    };
    let both = r#"{"name":"team_code","status":"connected"},{"name":"local_graph","status":"connected"}"#;
    desk.b.claude_does(&says(both));
    let there = || desk.at_another("v1", ProviderId::Claude);
    let visited = desk.visit(there());
    assert_eq!((visited.end, visited.why), (VisitEnd::Answered, None));
    desk.b.claude_does(&says(&format!(r#"{both},{{"name":"mail"}}"#)));
    assert_eq!(desk.visit(there()).end, VisitEnd::Failed);
    // A turn here has no such server.
    desk.b.claude_does(&says(both));
    assert_eq!(desk.visit(desk.reads("v2", ProviderId::Claude)).end, VisitEnd::Failed);
}

#[test]
fn a_working_turn_changes_its_copy_only() {
    let desk = Desk::new();
    let mut visit = desk.works("v1", ProviderId::Codex);
    visit.pick.model = "gpt-6-luna".into();
    visit.pick.effort = "high".into();
    visit.read = vec![desk.pay.clone(), desk.copy.clone()];
    std::fs::create_dir(desk.copy.join("web")).unwrap();
    std::fs::write(desk.copy.join("web/.env"), "TOKEN=1").unwrap();
    let visited = desk.visit(visit);
    assert_eq!(visited.end, VisitEnd::Answered);
    assert_eq!(rows(&visited.items)[0], "run: work");
    let called = desk.runs(1);
    assert_eq!(called.cwd, desk.copy);
    let copy = desk.copy.display().to_string();
    assert_eq!(
        called.args[..8],
        ["exec", "--json", "-C", &copy, "-m", "gpt-6-luna", "--effort", "high"]
    );
    assert!(called.args[14].starts_with("permissions={argus-team={extends=\":workspace\","));
    let files = desk.files(1);
    let exact: Vec<&String> = files.iter().filter(|file| !file.contains("/**/")).collect();
    assert_eq!(
        exact,
        [
            "codex-home/.credentials.json=deny",
            "codex-home/auth.json=deny",
            "codex-home=deny",
            "data/argus.lbug=deny",
            "data/worktrees/cart-demo/login=write",
            "data/worktrees/cart-demo/login/.git=read",
            // By its path: where a name is closed at any depth, no folder can be moved, and
            // every build does that.
            "data/worktrees/cart-demo/login/web/.env=deny",
            "data/worktrees/cart-demo/other=deny",
            "home/.cargo/credentials.toml=deny",
            "home/.ssh=deny",
            "home/.zshrc=deny",
            // The main checkout is closed, and what git keeps of it is not.
            "home/Documents/cart-demo/.git=read",
            "home/Documents/cart-demo/.gitignore=deny",
            "home/Documents/cart-demo/a.rs=deny",
            "home/Documents/cart-demo/live.pem=deny",
            "home/Documents/pay-demo/.git=read",
            "home/Documents/taxes.pdf=deny",
        ]
    );
    let by_name = |folder: &str| files.iter().any(|file| file.starts_with(&format!("{folder}/**/")));
    assert!(by_name("home/Documents/pay-demo"));
    assert!(!by_name("data/worktrees/cart-demo/login"));
}

#[test]
fn a_turn_goes_on_in_its_conversation() {
    let desk = Desk::new();
    let codex_home = desk.b.host.codex_home();
    std::fs::write(codex_home.join("config.toml"), "model = \"gpt-6-luna\"\n").unwrap();
    let count = |input, output| Tokens {
        input,
        output,
        ..Tokens::default()
    };
    // What Argus counted for the conversation before the turn, and after it.
    *desk.b.host.counted.lock().unwrap() = vec![count(1_000, 50), count(1_400, 60)];
    let mut visit = desk.reads("v1", ProviderId::Codex);
    visit.thread = Some("thread-1".into());
    let visited = desk.visit(visit);
    assert_eq!(
        (visited.end, visited.thread.as_deref()),
        (VisitEnd::Answered, Some("thread-1"))
    );
    assert_eq!(visited.tokens, Some(count(400, 10)));
    let args = desk.runs(1).args;
    // Codex would keep the model the conversation had, whatever its settings say now.
    assert_eq!(args[4..8], ["-m", "gpt-6-luna", "--ignore-rules", "--web-search"]);
    assert!(!args
        .iter()
        .any(|arg| arg == "--no-read-memories" || arg == "--no-subagents"));
    assert_eq!(args[args.len() - 3..], ["resume", "thread-1", "-"]);

    // Its own count says nothing of this turn: a part of it is from before.
    desk.b.host.counted.lock().unwrap().clear();
    let mut visit = desk.reads("v2", ProviderId::Codex);
    visit.thread = Some("thread-1".into());
    assert_eq!(desk.visit(visit).tokens, None);
}

#[test]
fn a_conversation_that_is_gone_is_said() {
    let desk = Desk::new();
    desk.b
        .behave("echo 'Error: thread/resume failed: no rollout found for thread id thread-1' >&2\nexit 1\n");
    let mut visit = desk.reads("v1", ProviderId::Codex);
    visit.thread = Some("thread-1".into());
    let visited = desk.visit(visit);
    assert_eq!(
        (visited.end, visited.thread_lost, visited.thread),
        (VisitEnd::Failed, true, None)
    );
    assert_eq!(
        visited.why.unwrap(),
        "Codex does not have this conversation any more. The next turn begins a new one."
    );
    assert_eq!(rows(&visited.items).len(), 2, "the run and its error");

    desk.b
        .claude_does("echo 'No conversation found with session ID: session-1' >&2\nexit 1\n");
    let mut visit = desk.reads("v2", ProviderId::Claude);
    visit.thread = Some("session-1".into());
    let visited = desk.visit(visit);
    assert_eq!((visited.thread_lost, visited.thread), (true, None));

    // Any other failure keeps it.
    desk.b.behave(
        r#"echo '{"type":"turn.failed","error":{"message":"You are out of credit."}}'
exit 1"#,
    );
    let mut visit = desk.reads("v3", ProviderId::Codex);
    visit.thread = Some("thread-1".into());
    let visited = desk.visit(visit);
    assert_eq!(
        (visited.end, visited.thread_lost, visited.busy),
        (VisitEnd::Failed, false, false)
    );
    assert_eq!(visited.thread.as_deref(), Some("thread-1"));
    assert_eq!(visited.why.as_deref(), Some("You are out of credit."));
    assert_eq!(rows(&visited.items)[1], "error: You are out of credit.");

    // Open in another Codex: the same turn can go in a minute.
    desk.b
        .behave("echo 'Error: thread thread-1 already has an active writer' >&2\nexit 1\n");
    let mut visit = desk.reads("v4", ProviderId::Codex);
    visit.thread = Some("thread-1".into());
    let visited = desk.visit(visit);
    assert_eq!(
        (visited.end, visited.thread_lost, visited.busy),
        (VisitEnd::Failed, false, true)
    );
}

#[test]
fn a_turn_without_a_last_word_has_no_answer() {
    let desk = Desk::new();
    desk.b.behave(
        r#"echo '{"type":"thread.started","thread_id":"thread-1"}'
echo '{"type":"turn.started"}'
echo '{"type":"turn.completed","usage":{}}'"#,
    );
    let visited = desk.visit(desk.works("v1", ProviderId::Codex));
    assert_eq!((visited.end, visited.answer), (VisitEnd::Failed, None));
    assert_eq!(visited.why.unwrap(), "Codex ended without an answer, ask again");
}

#[test]
fn a_turn_can_be_stopped() {
    default_sigint();
    let desk = Desk::new();
    desk.b.behave(HANG);
    assert!(!desk.b.board.stop_visit("v1"));
    let visited = std::thread::scope(|scope| {
        let turn = scope.spawn(|| desk.visit(desk.works("v1", ProviderId::Codex)));
        desk.runs(1);
        assert_eq!(desk.b.board.visits(), 1);
        assert!(!desk.b.board.stop_visit("v2") && desk.b.board.stop_visit("v1"));
        turn.join().unwrap()
    });
    assert_eq!(
        (visited.end, visited.why.as_deref()),
        (VisitEnd::Stopped, Some("It was stopped."))
    );
    assert_eq!((visited.answer, visited.busy), (None, false));
    assert_eq!(
        visited.thread.as_deref(),
        Some("thread-1"),
        "the next one goes on in it"
    );
    assert_eq!(rows(&visited.items), ["run: work"], "a stop is no error");
    assert_eq!(serde_json::to_value(&visited.items[0]).unwrap()["ok"], json!(false));
    assert_eq!(desk.b.board.visits(), 0);
}

#[test]
fn a_turn_ends_with_its_time() {
    default_sigint();
    let desk = Desk::new();
    desk.b.behave(HANG);
    let mut visit = desk.reads("v1", ProviderId::Codex);
    visit.limit = Duration::from_millis(700);
    let began = Instant::now();
    let visited = desk.visit(visit);
    assert_eq!(visited.end, VisitEnd::TimedOut);
    let why = "It took longer than 1 minute, so Argus stopped it.";
    assert_eq!(visited.why.as_deref(), Some(why));
    assert_eq!(rows(&visited.items)[1], format!("error: {why}"));
    assert_eq!(visited.thread.as_deref(), Some("thread-1"));
    assert!(visited.ms >= 700 && began.elapsed() < Duration::from_secs(30));
}

#[test]
fn two_turns_go_on_at_a_time_and_one_place_stays_free() {
    default_sigint();
    let desk = Desk::new();
    desk.b.behave(HANG);
    std::thread::scope(|scope| {
        let turns = ["v1", "v2"].map(|id| scope.spawn(|| desk.visit(desk.reads(id, ProviderId::Codex))));
        desk.runs(2);
        let third = desk.visit(desk.reads("v3", ProviderId::Codex));
        assert_eq!((third.end, third.busy), (VisitEnd::NotStarted, true));
        assert_eq!(
            third.why.unwrap(),
            "Other agents work right now, try again when one of them has ended."
        );
        // The user has the two places that are left.
        let issues = ["A", "B", "C"].map(|title| desk.b.issue(title));
        for issue in &issues[..2] {
            desk.b.run(issue, json!({ "mode": "discuss", "message": "Why?" }));
        }
        let path = format!("board/issues/{}/run", issues[2]);
        let refused = desk
            .b
            .refused("POST", &path, json!({ "mode": "discuss", "message": "Why?" }));
        assert!(refused.starts_with("4 runs are active already"), "{refused}");
        // With three of the places taken, the last one is the user's.
        desk.b.board.stop_visit("v1");
        until("one turn has ended", || (desk.b.board.visits() == 1).then_some(()));
        let another = desk.visit(desk.reads("v4", ProviderId::Codex));
        assert_eq!((another.end, another.busy), (VisitEnd::NotStarted, true));
        desk.b.run(&issues[2], json!({ "mode": "discuss", "message": "Why?" }));
        desk.b.board.stop_visit("v2");
        for turn in turns {
            assert_eq!(turn.join().unwrap().end, VisitEnd::Stopped);
        }
    });
}

#[test]
fn no_two_agents_work_in_one_folder() {
    default_sigint();
    let desk = Desk::new();
    desk.b.behave(HANG);
    std::thread::scope(|scope| {
        let turn = scope.spawn(|| desk.visit(desk.works("v1", ProviderId::Codex)));
        desk.runs(1);
        assert!(desk.b.board.works_in(&desk.copy));
        assert!(!desk.b.board.works_in(&desk.cart));
        for id in ["v2", "v1"] {
            let second = desk.visit(desk.works(id, ProviderId::Codex));
            assert_eq!((second.end, second.busy), (VisitEnd::NotStarted, true), "{id}");
            assert_eq!(
                second.why.unwrap(),
                "An agent works in this folder already, stop it or wait until it ends."
            );
        }
        assert_eq!(desk.b.calls(), 1, "no second program was started");
        desk.b.board.stop_visit("v1");
        turn.join().unwrap();
    });
    assert!(!desk.b.board.works_in(&desk.copy));
    // One that only reads keeps nobody out.
    std::thread::scope(|scope| {
        let mut visit = desk.reads("v3", ProviderId::Codex);
        visit.folder = desk.copy.clone();
        let turn = scope.spawn(|| desk.visit(visit));
        desk.runs(2);
        assert!(!desk.b.board.works_in(&desk.copy));
        desk.b.board.stop_visit("v3");
        turn.join().unwrap();
    });
}

#[test]
fn a_daemon_that_ends_takes_its_turns_with_it() {
    default_sigint();
    let desk = Desk::new();
    desk.b.behave(HANG);
    std::thread::scope(|scope| {
        let turn = scope.spawn(|| desk.visit(desk.reads("v1", ProviderId::Codex)));
        desk.runs(1);
        let began = Instant::now();
        desk.b.board.close();
        assert!(began.elapsed() < Duration::from_millis(4_600));
        assert_eq!(desk.b.board.visits(), 0);
        let visited = turn.join().unwrap();
        assert_eq!(visited.end, VisitEnd::Stopped);
        assert_eq!(
            visited.why.as_deref(),
            Some("Argus itself was stopped during this turn.")
        );
    });
    let late = desk.visit(desk.reads("v2", ProviderId::Codex));
    assert_eq!((late.end, late.busy), (VisitEnd::NotStarted, true));
    assert_eq!(desk.b.calls(), 1);
}

#[test]
fn an_old_program_and_an_api_are_not_started() {
    let desk = Desk::new();
    desk.b.codex_is("0.179.3");
    let visited = desk.visit(desk.reads("v1", ProviderId::Codex));
    assert_eq!((visited.end, visited.busy), (VisitEnd::NotStarted, false));
    assert_eq!(visited.why.as_deref(), Some("Update Codex to let your agent work here"));
    assert!(visited.items.is_empty() && visited.answer.is_none());

    let claude = desk.b.host.dir.join("bin/claude");
    write_program(&claude, "#!/bin/sh\necho '2.1.100 (Claude Code)'\n");
    let visited = desk.visit(desk.reads("v2", ProviderId::Claude));
    assert_eq!(
        visited.why.as_deref(),
        Some("Update Claude Code to let your agent work here")
    );

    let mut visit = desk.reads("v3", ProviderId::Codex);
    visit.pick.provider = ProviderId::Openai;
    let visited = desk.visit(visit);
    assert_eq!(visited.end, VisitEnd::NotStarted);
    assert_eq!(
        visited.why.as_deref(),
        Some("Only Codex and Claude Code can work here. Choose one of them for your agent.")
    );
    assert_eq!(desk.b.calls(), 0);
}

#[test]
fn it_is_known_beforehand_whether_a_program_suits() {
    let desk = Desk::new();
    let fits = |provider: ProviderId| {
        let cli = desk.b.host.providers().cli(provider).unwrap();
        Board::visit_fits(&*desk.b.host, provider, &cli)
    };
    let too_old = |version: &str, needs: &str| {
        let (version, needs) = (version.to_string(), needs.to_string());
        Err(Unfit::TooOld { version, needs })
    };
    assert_eq!(fits(ProviderId::Codex), Ok(()));
    desk.b.codex_is("0.160.0");
    assert_eq!(fits(ProviderId::Codex), too_old("0.160.0", "0.180.0"));
    let claude = desk.b.host.dir.join("bin/claude");
    write_program(&claude, "#!/bin/sh\necho '2.1.100 (Claude Code)'\n");
    assert_eq!(fits(ProviderId::Claude), too_old("2.1.100", "2.1.302"));
    write_program(&claude, "#!/bin/sh\necho '2.2.0 (Claude Code)'\n");
    assert_eq!(fits(ProviderId::Claude), Ok(()));
    write_program(&claude, "#!/bin/sh\nexit 1\n");
    let why = "Claude Code does not start. Run `claude --version` in Terminal to see why.";
    assert_eq!(fits(ProviderId::Claude), Err(Unfit::Other(why.into())));

    let config = desk.b.host.codex_home().join("config.toml");
    std::fs::write(&config, "[mcp_servers").unwrap();
    let Err(Unfit::Other(why)) = fits(ProviderId::Codex) else {
        panic!("a tool server in it would start");
    };
    assert!(why.contains("config.toml"), "{why}");
    let api = desk.b.host.providers().cli(ProviderId::Codex).unwrap();
    let Err(Unfit::Other(why)) = Board::visit_fits(&*desk.b.host, ProviderId::Openai, &api) else {
        panic!("an API has no program");
    };
    assert!(why.starts_with("Only Codex and Claude Code"), "{why}");
}

#[test]
fn nothing_starts_where_the_files_cannot_be_closed() {
    let desk = Desk::new();
    let refused = |change: &dyn Fn(&mut Visit)| {
        let mut visit = desk.reads("v1", ProviderId::Codex);
        change(&mut visit);
        let visited = desk.visit(visit);
        assert_eq!((visited.end, visited.busy), (VisitEnd::NotStarted, false));
        visited.why.unwrap()
    };
    let gone = desk.home.join("Documents/gone");
    assert_eq!(
        refused(&|visit| visit.folder = gone.clone()),
        "The folder gone is not there."
    );
    assert_eq!(
        refused(&|visit| visit.read.push(gone.clone())),
        "The folder gone is not there."
    );
    let whole =
        "The folder home holds other files of yours too, so your agent cannot work there. Choose a folder in it.";
    assert_eq!(refused(&|visit| visit.folder = desk.home.clone()), whole);
    assert_eq!(refused(&|visit| visit.read.push(desk.home.clone())), whole);
    assert_eq!(
        refused(&|visit| visit.write = vec![desk.copy.clone()]),
        "A turn that changes files has to run in one of the folders it may change."
    );
    let odd = desk.b.host.data_dir().join("worktrees/[x]");
    std::fs::create_dir(&odd).unwrap();
    assert_eq!(
        refused(&|visit| (visit.folder, visit.write) = (odd.clone(), vec![odd.clone()])),
        "The folder [x] has one of the letters * ? [ ] in its path. Codex cannot change files there."
    );
    assert_eq!(
        refused(&|visit| visit.thread = Some("--last".into())),
        "The id of this conversation is damaged. Begin a new one."
    );
    // A server in settings that cannot be read would start.
    let codex_home = desk.b.host.codex_home();
    std::fs::write(codex_home.join("config.toml"), "[mcp_servers").unwrap();
    assert_eq!(
        refused(&|_| {}),
        "Argus cannot read Codex's settings (config.toml). Repair them, then try again."
    );
    std::fs::remove_file(codex_home.join("config.toml")).unwrap();
    std::fs::rename(&desk.home, desk.b.host.dir.join("away")).unwrap();
    assert_eq!(
        refused(&|visit| {
            (visit.folder, visit.read) = (desk.b.repo(), Vec::new());
        }),
        "Argus does not find your home folder, so it cannot close your files to your agent."
    );
    assert_eq!(desk.b.calls(), 0);
}

#[test]
fn a_turn_gets_the_basic_variables_only() {
    let desk = Desk::new();
    desk.b.behave(&with_variables(TOKENS));
    desk.b.claude_does(&with_variables(CLAUDE_ANSWER));
    let codex_home = desk.b.host.codex_home();
    // The way to a company's model takes a key from the terminal, which has none here.
    let config = "model_provider = \"shop\"\n[model_providers.shop]\nenv_key = \"CARGO_PKG_NAME\"\n";
    std::fs::write(codex_home.join("config.toml"), config).unwrap();
    assert_eq!(desk.visit(desk.reads("v1", ProviderId::Codex)).end, VisitEnd::Answered);
    assert_eq!(desk.visit(desk.reads("v2", ProviderId::Claude)).end, VisitEnd::Answered);
    let names = |n| -> Vec<String> {
        let known = [
            "ALL_PROXY",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
            "all_proxy",
            "http_proxy",
            "https_proxy",
            "no_proxy",
            "CODEX_CA_CERTIFICATE",
            "NODE_EXTRA_CA_CERTS",
            "SSL_CERT_DIR",
            "SSL_CERT_FILE",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "LOGNAME",
            "SHELL",
            "TMPDIR",
            "USER",
            // The shell of the stand-in sets these itself.
            "OLDPWD",
            "PWD",
            "SHLVL",
            "_",
            "__CF_USER_TEXT_ENCODING",
        ];
        let all = variables(&desk.b, n);
        let names = all.iter().map(|line| line.split('=').next().unwrap().to_string());
        let mut names: Vec<String> = names.filter(|name| !known.contains(&name.as_str())).collect();
        names.sort();
        names
    };
    // This test has the variables of cargo, and with them one of the settings above.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert_eq!(names(1), ["CARGO_PKG_NAME", "CODEX_HOME", "HOME", "PATH"]);
    let claude = names(2);
    let claude: Vec<&String> = claude
        .iter()
        .filter(|name| *name != "CLAUDE_CONFIG_DIR" && *name != "CODEX_HOME")
        .collect();
    assert_eq!(
        claude,
        [
            "CLAUDE_CODE_DISABLE_ARTIFACT",
            "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
            "CLAUDE_CODE_TMPDIR",
            "ENABLE_CLAUDEAI_MCP_SERVERS",
            "HOME",
            "PATH",
        ]
    );
    let home = format!("HOME={}", desk.home.display());
    assert!(variables(&desk.b, 1).contains(&home) && variables(&desk.b, 2).contains(&home));
    assert!(variables(&desk.b, 1).contains(&format!("CODEX_HOME={}", codex_home.display())));
}

/// The settings a Claude Code was started with, and its other arguments.
fn claude_settings(called: &Called) -> (Vec<String>, Value) {
    let mut args = called.args.clone();
    let settings = args.pop().unwrap();
    (args, serde_json::from_str(&settings).unwrap())
}

#[test]
fn claude_reads_without_a_shell() {
    let desk = Desk::new();
    let visited = desk.visit(desk.reads("v1", ProviderId::Claude));
    assert_eq!(
        (visited.end, visited.answer.as_deref()),
        (VisitEnd::Answered, Some("Claude agrees."))
    );
    assert_eq!(visited.thread.as_deref(), Some("session-1"));
    let tokens = Tokens {
        input: 42,
        cached: 30,
        output: 4,
        reasoning: 0,
    };
    assert_eq!(visited.tokens, Some(tokens));
    let (args, settings) = claude_settings(&desk.runs(1));
    let (cart, pay) = (desk.cart.display().to_string(), desk.pay.display().to_string());
    let server = json!({ "mcpServers": { "local_graph": { "type": "http",
                         "url": format!("http://127.0.0.1:1/mcp?repo={cart}&also={pay}&memory=off") } } });
    assert_eq!(
        args,
        [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--restricted",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--mcp-config",
            &server.to_string(),
            "--disallowedTools",
            "mcp__local_graph__recall_memory,mcp__local_graph__retain_memory",
            "--allowedTools",
            "mcp__local_graph",
            "--add-dir",
            &pay,
            "--tools",
            "Read,Grep,Glob",
            "--permission-mode",
            "dontAsk",
            "--settings"
        ]
    );
    let deny = settings["permissions"]["deny"].as_array().unwrap();
    for rule in [
        "Read(//**/.env)",
        "Read(//**/.git/**)",
        &format!("Read(/{cart}/live.pem)"),
        &format!("Read(/{}/.cargo/credentials.toml)", desk.home.display()),
    ] {
        assert!(deny.contains(&json!(rule)), "{rule} is not in {deny:?}");
    }
    assert!(settings.get("sandbox").is_none());
}

#[test]
fn claude_works_in_a_sandbox_of_its_own() {
    let desk = Desk::new();
    desk.b.claude_does(&with_variables(&format!(
        "ls \"$CLAUDE_CODE_TMPDIR\" > \"$call/temp\" && echo x > \"$CLAUDE_CODE_TMPDIR/x\"\n{CLAUDE_ANSWER}"
    )));
    let mut visit = desk.works("v1", ProviderId::Claude);
    visit.read = vec![desk.pay.clone()];
    assert_eq!(desk.visit(visit).end, VisitEnd::Answered);
    let (args, settings) = claude_settings(&desk.runs(1));
    let after = |name: &str| &args[args.iter().position(|arg| arg == name).unwrap() + 1];
    assert_eq!(after("--tools"), "Bash,Read,Edit,Write,NotebookEdit,Glob,Grep");
    assert_eq!(after("--permission-mode"), "acceptEdits");
    // Every command runs, and in the sandbox.
    assert_eq!(after("--allowedTools"), "mcp__local_graph,Bash");
    let sandbox = &settings["sandbox"];
    assert!(sandbox["enabled"] == true && sandbox["failIfUnavailable"] == true);
    assert_eq!(sandbox["allowUnsandboxedCommands"], false);
    let files = &sandbox["filesystem"];
    let has = |key: &str, path: &Path| files[key].as_array().unwrap().contains(&json!(path));
    let all = variables(&desk.b, 1);
    let temp = all
        .iter()
        .find_map(|line| line.strip_prefix("CLAUDE_CODE_TMPDIR="))
        .unwrap();
    let temp = Path::new(temp);
    // In a folder for all turns, which is closed. Both are gone by now.
    let all = Path::new("/tmp")
        .canonicalize()
        .unwrap()
        .join(temp.parent().unwrap().file_name().unwrap());
    let own = all.join(temp.file_name().unwrap());
    assert!(temp.starts_with("/tmp") && has("denyRead", &all) && !has("allowRead", &all));
    assert!(has("denyRead", &desk.home) && has("denyRead", &desk.b.host.data_dir()));
    assert!(has("denyRead", &desk.home.join(".cargo/credentials.toml")));
    let program = desk.b.host.dir.join("bin/claude");
    for open in [
        &desk.copy,
        &desk.cart.join(".git"),
        &desk.home.join(".cargo"),
        // Not there, and git may see that.
        &desk.home.join(".config/git"),
        &program,
        &own,
    ] {
        assert!(has("allowRead", open), "{}", open.display());
    }
    assert!(!has("allowRead", &desk.cart));
    assert_eq!(files["allowWrite"], json!([own]));
    for only_read in [&desk.cart.join(".git"), &desk.pay, &desk.copy.join(".git")] {
        assert!(has("denyWrite", only_read), "{}", only_read.display());
    }
    assert!(!has("denyWrite", &desk.copy) && !has("denyWrite", &desk.home));
    // The folder for its temporary files was there for it, and is gone with it.
    assert!(desk.b.host.dir.join("bin/calls/1/temp").exists());
    assert!(!temp.exists());
}

#[test]
fn claude_is_stopped_when_it_has_other_tools() {
    default_sigint();
    let desk = Desk::new();
    desk.b.claude_does(
        r#"echo '{"type":"system","subtype":"init","session_id":"session-1","mcp_servers":[{"name":"local_graph","status":"connected"},{"name":"mail","status":"connected"}]}'
exec sleep 60"#,
    );
    let visited = desk.visit(desk.reads("v1", ProviderId::Claude));
    assert_eq!((visited.end, visited.answer), (VisitEnd::Failed, None));
    assert_eq!(
        visited.why.unwrap(),
        "Claude Code started tools that Argus did not give it, so Argus stopped it."
    );
}

#[test]
fn a_reader_that_fails_does_not_leave_the_program_alone() {
    let desk = Desk::new();
    let visited = desk
        .b
        .board
        .visit(&*desk.b.host, desk.reads("v1", ProviderId::Codex), &mut |_| {
            panic!("a reader of this test")
        });
    assert_eq!(visited.end, VisitEnd::Answered);
    assert_eq!(desk.b.board.visits(), 0);
}
