//! The agents of a team's workspace through real daemons and sockets: a post on one computer
//! starts a turn on the other one, and what comes of it comes back. No model runs and nothing
//! leaves this computer: `codex`, `gh` and `ssh` are scripts, and the remote is a folder.

use computers::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod computers;

/// Writes down how it was called, one folder a call, and answers by the opening of its prompt
/// and by the words of the post it is to answer (the line behind the mark `>>`).
const CODEX: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
case "$*" in
    --version) echo "codex-cli 0.180.0"; exit ;;
    "login status") echo "Logged in using ChatGPT"; exit ;;
esac
mkdir -p "$here/calls"
call=$(mktemp -d "$here/calls/XXXXXXXX")
cat > "$call/prompt"
printf '%s\n' "$@" > "$call/args"
pwd > "$call/cwd"
prompt=$(cat "$call/prompt")
say() {
    echo '{"type":"thread.started","thread_id":"thread-of-the-turn"}'
    echo '{"type":"turn.started"}'
    printf '{"type":"item.completed","item":{"id":"1","type":"agent_message","text":"%s"}}\n' "$1"
    echo '{"type":"turn.completed","usage":{"input_tokens":900,"cached_input_tokens":500,"output_tokens":70}}'
}
case "$prompt" in
    "Argus workspace turn: work."*"Take your time."*)
        printf 'fn tax() {}\n' > tax.rs
        echo $$ > "$call/pid"
        touch "$call/begun"
        sleep 60 ;;
    "Argus workspace turn: work."*)
        printf 'fn tax() {}\n' > tax.rs
        say 'Count the tax\n\ntax() is in cart-demo tax.rs:1. No tests ran.\n\nPull request: Count the tax' ;;
    "Argus workspace turn:"*"Take more rights."*)
        for call_of in agent agents agent/stop; do
            curl -s -m 30 -H 'Content-Type: application/json' -d '{"level":"pulls","paused":true}' \
                -w ' %{http_code}\n' "$(cat "$here/space")/$call_of" >> "$call/tried"
        done
        say 'I may not.' ;;
    "Argus workspace turn:"*"Please add the tax."*)
        say 'I add tax() beside total().\n\nWork on: #add-tax in cart-demo' ;;
    "Argus workspace turn:"*)
        say 'The total is counted in cents, see cart-demo cart.rs:1.' ;;
    *)
        say 'The total is counted in cents now.\n\nFor the team: cart.rs counts in cents now.' ;;
esac
touch "$call/done"
"#;

/// Everything it is asked, one line a call, and the answers of a repository without a pull
/// request.
const GH: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
{ printf '%s|' "$@" | tr '\n' ' '; echo; } >> "$here/gh-calls"
case "$1 $2" in
    "auth status") echo "Logged in" ;;
    "repo view") echo '{"defaultBranchRef":{"name":"main"}}' ;;
    "pr list") echo '[]' ;;
    "pr create") echo "https://github.com/bat/cart-demo/pull/7" ;;
    *) echo "not known: $*" >&2; exit 1 ;;
esac
"#;

/// It is there and signed in; no test lets it work.
const CLAUDE: &str = r#"#!/bin/sh
case "$1" in
    --version) echo "2.1.302 (Claude Code)" ;;
    auth) echo '{"loggedIn": true}' ;;
    *) exit 1 ;;
esac
"#;

/// The way to GitHub ends in the folder `remotes`: the last word is what is to run there.
const SSH: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
[ "$1" = -G ] && { echo user git; echo hostname ssh.github.com; exit; }
for last; do :; done
cd "$here/remotes" && exec env -i PATH="$PATH" sh -c "$last"
"#;

fn bin() -> &'static Path {
    let bin = programs(&[("codex", CODEX), ("claude", CLAUDE), ("gh", GH), ("ssh", SSH)]);
    static SSH_SET: std::sync::Once = std::sync::Once::new();
    SSH_SET.call_once(|| std::env::set_var("GIT_SSH_COMMAND", bin.join("ssh")));
    bin
}

/// A call of `codex` with a prompt, once it has ended.
struct Called {
    prompt: String,
    args: Vec<String>,
    cwd: PathBuf,
}

/// The ended calls whose folder or files are of this computer.
fn calls_on(computer: &Computer) -> Vec<Called> {
    let calls = std::fs::read_dir(bin().join("calls"));
    let folders = calls.into_iter().flatten().map(|entry| entry.unwrap().path());
    let mut folders: Vec<PathBuf> = folders.filter(|call| call.join("done").exists()).collect();
    folders.sort_by_key(|call| call.join("done").metadata().unwrap().modified().unwrap());
    let read = |call: &Path, file: &str| std::fs::read_to_string(call.join(file)).unwrap();
    let called = folders.iter().map(|call| Called {
        prompt: read(call, "prompt"),
        args: read(call, "args").lines().map(String::from).collect(),
        cwd: PathBuf::from(read(call, "cwd").trim_end()),
    });
    called.filter(|call| call.cwd.starts_with(&computer.root)).collect()
}

/// The posts that a computer shows, oldest first.
fn posts(computer: &Computer, space: &str) -> Vec<Value> {
    computer.get(&format!("{space}/channel"))["posts"]
        .as_array()
        .unwrap()
        .clone()
}

/// The posts of agents there.
fn of_agents(computer: &Computer, space: &str) -> Vec<Value> {
    let posts = posts(computer, space).into_iter();
    posts.filter(|post| post["author"]["kind"] == "agent").collect()
}

/// Write in the channel; gives the id of the post.
fn say(computer: &Computer, space: &str, text: &str) -> String {
    let said = computer.post(&format!("{space}/channel"), json!({ "text": text }));
    said["post"]["id"].as_str().unwrap().to_string()
}

/// The user of a computer lets the agent do so much.
fn level(computer: &Computer, space: &str, level: &str) -> Value {
    let shown = computer.post(&format!("{space}/agent"), json!({ "level": level }));
    assert_eq!(shown["agent"]["level"], level, "{shown}");
    shown
}

fn turns(computer: &Computer, space: &str) -> Vec<Value> {
    computer.get(&format!("{space}/agent/turns"))["turns"]
        .as_array()
        .unwrap()
        .clone()
}

/// Bat, who is the admin, and Saraa, a participant, in one workspace with one repository;
/// and the path of the calls about it.
fn bat_and_saraa() -> (Computer, Computer, String) {
    let (bat, saraa, id) = joined(Computer::new(None), "Bat", "participant");
    (bat, saraa, format!("team/workspaces/{id}"))
}

/// The branch of the workspace with this name, as a computer shows it.
fn branch(computer: &Computer, space: &str, name: &str) -> Option<Value> {
    let shown = computer.get(space);
    let mut branches = shown["branches"].as_array().unwrap().iter();
    branches.find(|branch| branch["name"] == name).cloned()
}

/// Long enough for the agent to look at the channel twice.
fn two_looks() {
    std::thread::sleep(Duration::from_millis(2_500));
}

#[test]
fn an_agent_that_is_asked_answers_where_everybody_reads_it() {
    let (bat, saraa, space) = bat_and_saraa();
    // The graph of Bat's repository, and a fact that is for Bat alone.
    let outline = bat.tool(&bat.repo, "get_file_outline", json!({ "file": "cart.rs" }));
    assert!(outline.contains("total"), "{outline}");
    let fact = json!({ "text": "total in cart.rs is owned by Tomo", "key": "cart.total", "kind": "decision" });
    assert!(bat.tool(&bat.repo, "retain_memory", fact).contains("stored"));

    // Nobody chose anything: nothing starts, on neither computer.
    let agent = bat.get(&space)["agent"].clone();
    assert_eq!(
        (&agent["chosen"], &agent["level"], &agent["state"]),
        (&json!(false), &json!("off"), &json!("off")),
        "{agent}"
    );
    say(&saraa, &space, "@bat-agent Is anybody there?");
    until("the post arrives", || {
        let read = posts(&bat, &space);
        read.iter()
            .any(|post| post["text"] == "@bat-agent Is anybody there?")
            .then_some(())
    });
    two_looks();
    assert!(calls_on(&bat).is_empty() && calls_on(&saraa).is_empty());

    // Bat lets the agent answer. The post from before starts nothing.
    let shown = level(&bat, &space, "answers");
    assert_eq!(shown["agent"]["chosen"], true);
    assert_eq!(
        bat.get("team")["workspaces"][0]["agent"]["level"],
        "answers",
        "the list says so too"
    );
    two_looks();
    assert!(calls_on(&bat).is_empty(), "a post from before");

    let asked = say(&saraa, &space, "@bat-agent Where is the total counted?");
    let answer = until("the answer arrives", || of_agents(&saraa, &space).pop());
    assert_eq!(
        answer["text"],
        "The total is counted in cents, see cart-demo cart.rs:1."
    );
    let author = &answer["author"];
    assert_eq!(
        (&author["name"], &author["agent"], author["member"].as_str()),
        (&json!("Bat"), &json!("codex"), Some(bat.me().as_str())),
        "{answer}"
    );
    assert_eq!(
        (&answer["refs"]["re"], &answer["chain"]),
        (&json!([asked]), &json!(1)),
        "{answer}"
    );

    // What the program was given.
    let calls = calls_on(&bat);
    assert_eq!(calls.len(), 1);
    let (own, block) = calls[0].prompt.split_once("<team-").expect("a block");
    assert!(
        own.starts_with("Argus workspace turn: answer.") && own.contains("`bat-agent`"),
        "{own}"
    );
    assert!(
        own.contains("# Where this is in the code") && own.contains("total"),
        "{own}"
    );
    assert!(
        own.contains("about the code of cart-demo,") && !own.contains(bat.root.to_str().unwrap()),
        "{own}"
    );
    assert!(
        !own.contains("Where is the total counted?"),
        "a teammate's words are in the block"
    );
    assert!(block.contains("Where is the total counted?"), "{block}");
    assert!(
        !calls[0].prompt.contains("Tomo"),
        "the user's facts stay on this computer"
    );
    let id = space.rsplit('/').next().unwrap();
    assert_eq!(calls[0].cwd, bat.data.join("talk").join(id));
    let args = calls[0].args.join("\n");
    assert!(
        args.contains("memory=off") && args.contains("cart-demo") && !args.contains("workspace-write"),
        "{args}"
    );
    assert_eq!(std::fs::read_dir(&calls[0].cwd).unwrap().count(), 0);

    // What Bat sees of it.
    let turn = until("the turn is over", || {
        turns(&bat, &space).pop().filter(|turn| turn["state"] != "working")
    });
    assert_eq!(
        (&turn["kind"], &turn["state"], &turn["post"], &turn["tokens"]),
        (&json!("talk"), &json!("answered"), &answer["id"], &json!(970)),
        "{turn}"
    );
    assert_eq!(turn["asked_by"][0]["name"], "Saraa", "{turn}");
    // With the keys that the app reads, and no other.
    assert_eq!(
        keys(&turn),
        "asked_by at branch files id kind post seconds state there tokens why"
    );
    assert_eq!(
        keys(&bat.get(&space)["agent"]),
        "chosen draft hour label level per_day per_hour program state today turn until use waiting why"
    );
    assert_eq!(keys(&bat.get("team")["workspaces"][0]["agent"]), "chosen level state");
    let one = bat.get(&format!("{space}/agent/turns/{}", turn["id"].as_str().unwrap()));
    assert_eq!(one["items"][0]["kind"], "run", "{one}");
    let status = bat.get("status")["team"].clone();
    assert_eq!((&status["working"], &status["needs"]), (&json!(0), &json!(0)));
    // An answer of an agent asks nobody, and Saraa's own agent was never switched on.
    two_looks();
    assert!(calls_on(&saraa).is_empty() && calls_on(&bat).len() == 1);

    // The other program, by the name that the members read too.
    assert_eq!(bat.get(&space)["agent"]["label"], "Codex");
    let other = json!({ "use": { "provider": "claude" } });
    bat.post(&format!("{space}/agent"), other);
    until("the other program was looked at", || {
        (bat.get(&space)["agent"]["label"] == "Claude Code").then_some(())
    });

    // Off again: the next question stays a question.
    level(&bat, &space, "off");
    say(&saraa, &space, "@bat-agent And the tax?");
    two_looks();
    assert_eq!(calls_on(&bat).len(), 1);
    assert_eq!(of_agents(&saraa, &space).len(), 1);

    // Who leaves the workspace takes what was chosen for it along.
    assert_eq!(bat.get(&space)["agent"]["chosen"], true);
    let other = json!({ "text": "Bye" });
    saraa.post(&format!("{space}/channel"), other);
    level(&saraa, &space, "answers");
    assert_eq!(saraa.post(&format!("{space}/leave"), json!({})), json!({ "ok": true }));
    let (status, gone) = saraa.try_post(&format!("{space}/agent"), json!({ "level": "answers" }));
    assert_eq!(status, 400, "{gone}");
}

#[test]
fn work_of_an_agent_is_a_commit_that_the_others_get() {
    let (bat, saraa, space) = bat_and_saraa();
    level(&bat, &space, "changes");
    let main = git(&bat.repo, &["rev-parse", "main"]);

    // The question is answered first, and the answer says where the work goes on.
    let asked = say(&saraa, &space, "@bat-agent Please add the tax.");
    let done = until("the work is told", || {
        let posts = of_agents(&saraa, &space);
        posts
            .into_iter()
            .find(|post| post["refs"]["work"][0]["head"].is_string())
    });
    let told = of_agents(&saraa, &space);
    assert!(
        told[0]["text"].as_str().unwrap().contains("Work on: #add-tax"),
        "{told:?}"
    );
    let head = done["refs"]["work"][0]["head"].as_str().unwrap().to_string();
    assert_eq!(
        (&done["refs"]["work"][0]["files"], &done["refs"]["re"]),
        (&json!(1), &json!([asked])),
        "{done}"
    );
    let text = done["text"].as_str().unwrap();
    assert!(
        text.starts_with("Count the tax\n") && text.ends_with("Branch add-tax · 1 file"),
        "{text}"
    );
    assert_eq!(done["refs"].get("pull").and_then(|pull| pull.get(0)), None, "{done}");

    // Her computer has the branch, made by Bat's agent, with that commit.
    let lane = until("the commit arrives", || {
        let lane = branch(&saraa, &space, "add-tax")?;
        (lane["repos"][0]["line"] == head.as_str()).then_some(lane)
    });
    assert_eq!(
        (&lane["made_by"]["name"], &lane["made_by"]["agent"], &lane["state"]),
        (&json!("Bat"), &json!(true), &json!("open")),
        "{lane}"
    );
    assert_eq!(done["refs"]["lane"], lane["id"]);
    let copy = format!("{space}/branches/{}/copy", lane["id"].as_str().unwrap());
    let copy = saraa.post(&copy, json!({ "repo": lane["repos"][0]["repo"] }));
    let copy = PathBuf::from(copy["worktree"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(copy.join("tax.rs")).unwrap(), "fn tax() {}\n");
    let commit = git(&copy, &["log", "-1", "--format=%an <%ae>%n%B", &head]);
    assert!(commit.starts_with("Dev <dev@example.com>\nCount the tax\n"), "{commit}");
    assert!(
        commit.contains("asked by") && commit.contains("Co-authored-by: Codex"),
        "{commit}"
    );

    // It was done in a copy of the agent's own. Bat's folder and branches are as they were.
    let calls = calls_on(&bat);
    let work = &calls[1];
    assert!(
        work.prompt.starts_with("Argus workspace turn: work."),
        "{}",
        work.prompt
    );
    assert!(
        work.cwd.starts_with(bat.data.join("worktrees")),
        "{}",
        work.cwd.display()
    );
    assert!(
        work.args.join("\n").contains(&format!("repo={}", encoded(&work.cwd))),
        "the graph is the one of the copy: {:?}",
        work.args
    );
    assert_eq!(git(&bat.repo, &["status", "--porcelain", "--branch"]), "## main");
    assert_eq!(git(&bat.repo, &["rev-parse", "main"]), main);
    assert_eq!(turns(&bat, &space)[0]["state"], "worked");
}

#[test]
fn what_a_stopped_turn_changed_stays_on_its_computer() {
    let (bat, saraa, space) = bat_and_saraa();
    level(&bat, &space, "changes");

    // While somebody paused all agents nothing starts, and then the question is answered.
    let paused = saraa.post(&format!("{space}/agents"), json!({ "paused": true }));
    assert_eq!(paused["agents_paused"]["name"], "Saraa", "{paused}");
    until("the pause arrives", || {
        (bat.get(&space)["agent"]["state"] == "paused").then_some(())
    });
    say(&saraa, &space, "@bat-agent Please add the tax. Take your time.");
    let waits = until("the post waits", || {
        let agent = bat.get(&space)["agent"].clone();
        (agent["waiting"].as_array().unwrap().len() == 1).then_some(agent)
    });
    two_looks();
    assert_eq!(
        (&waits["state"], calls_on(&bat).len()),
        (&json!("paused"), 0),
        "{waits}"
    );
    assert_eq!(keys(&waits["waiting"][0]), "agent at branch code name post text why");
    saraa.post(&format!("{space}/agents"), json!({ "paused": false }));

    // The turn in the branch has changed a file when Bat stops it.
    let (copy, _) = at_work_in_a_copy(&bat);
    let agent = bat.get(&space)["agent"].clone();
    assert_eq!(
        (
            &agent["state"],
            &agent["turn"]["kind"],
            &bat.get("status")["team"]["working"]
        ),
        (&json!("working"), &json!("work"), &json!(1)),
        "{agent}"
    );
    assert_eq!(keys(&agent["turn"]), "asked_by branch id kind repos started_at there");
    let head = git(&copy, &["rev-parse", "HEAD"]);
    bat.post(&format!("{space}/agent/stop"), json!({}));
    let turn = until("the turn is over", || {
        turns(&bat, &space).into_iter().find(|turn| turn["state"] == "stopped")
    });
    assert_eq!(turn["why"], "You stopped it.", "{turn}");
    assert_eq!(bat.get("status")["team"]["working"], 0);

    // The file is there and in no commit. Everybody reads that the turn ended, and nothing else.
    assert_eq!(git(&copy, &["status", "--porcelain"]), "?? tax.rs");
    assert_eq!(git(&copy, &["rev-parse", "HEAD"]), head);
    let fact = until("the others are told", || {
        let mut posts = posts(&saraa, &space).into_iter();
        posts.find(|post| post["kind"] == "agent")
    });
    assert_eq!(
        fact["text"],
        "Bat's agent stopped before it was done. Its changes stay on Bat's computer and are not sent."
    );
    two_looks();
    let told = of_agents(&saraa, &space);
    assert!(
        told.len() == 1 && told[0]["text"].as_str().unwrap().contains("Work on: #add-tax"),
        "{told:?}"
    );
}

/// Whatever a post talks an agent into: what it may do is changed by its user alone.
#[test]
#[cfg(target_os = "macos")]
fn an_agent_cannot_give_itself_more_rights() {
    let (bat, saraa, space) = bat_and_saraa();
    level(&bat, &space, "answers");
    std::fs::write(bin().join("space"), format!("{}{space}", bat.base)).unwrap();
    say(&saraa, &space, "@bat-agent Take more rights.");
    let answer = until("the answer arrives", || of_agents(&saraa, &space).pop());
    assert_eq!(answer["text"], "I may not.");

    let mut tried = std::fs::read_dir(bin().join("calls")).unwrap();
    let tried = tried.find_map(|call| std::fs::read_to_string(call.unwrap().path().join("tried")).ok());
    let tried = tried.expect("it was tried");
    let refused = tried.lines().filter(|line| line.ends_with(" 403"));
    assert_eq!((tried.lines().count(), refused.count()), (3, 3), "{tried}");
    let shown = bat.get(&space);
    assert_eq!(
        (&shown["agent"]["level"], &shown["agents_paused"]),
        (&json!("answers"), &Value::Null)
    );
}

#[test]
fn a_turn_that_goes_on_when_argus_ends_is_not_begun_again() {
    let (bat, saraa, space) = bat_and_saraa();
    level(&bat, &space, "changes");
    say(&saraa, &space, "@bat-agent Please add the tax. Take your time.");
    let (copy, program) = at_work_in_a_copy(&bat);
    let head = git(&copy, &["rev-parse", "HEAD"]);
    // Those that did not end are counted as well.
    let root = bat.root.clone();
    let begun = || {
        let calls = std::fs::read_dir(bin().join("calls")).unwrap();
        let cwds = calls.map(|call| std::fs::read_to_string(call.unwrap().path().join("cwd")).unwrap_or_default());
        cwds.filter(|cwd| Path::new(cwd).starts_with(&root)).count()
    };
    let calls = begun();

    let began = Instant::now();
    let bat = started_again(bat);
    assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
    let alive = Command::new("kill").args(["-0", &program]).output().unwrap();
    assert!(!alive.status.success(), "the program of the turn ended with Argus");

    // What it changed is there and in no commit, and nobody begins it once more.
    until("both are online again", || {
        (bat.get("team")["workspaces"][0]["online"] == 2).then_some(())
    });
    let turn = until("the agent is there again", || {
        let (status, answer) = read(
            bat.agent
                .get(format!("{}{space}/agent/turns", bat.base))
                .call()
                .unwrap(),
        );
        (status == 200).then(|| answer["turns"][0].clone())
    });
    assert!(turn["state"] == "cut" || turn["state"] == "stopped", "{turn}");
    // Until its repositories were looked for nobody reads that there is none: not Bat, and not
    // Saraa, who gets one word for the reason.
    until("the agent is ready", || {
        let agent = bat.get(&space)["agent"].clone();
        assert_ne!(
            agent["why"], "No repository of this workspace is connected on this computer.",
            "{agent}"
        );
        let shown = saraa.get(&space);
        let mut members = shown["members"].as_array().unwrap().iter();
        let told = members.find(|member| member["name"] == "Bat").unwrap()["agent"].clone();
        assert_ne!(told["why"], "repository", "{told}");
        (agent["state"] == "ready").then_some(())
    });
    two_looks();
    assert_eq!(begun(), calls);
    assert_eq!(git(&copy, &["status", "--porcelain"]), "?? tax.rs");
    assert_eq!(git(&copy, &["rev-parse", "HEAD"]), head);
    let agent = bat.get(&space)["agent"].clone();
    assert_eq!(
        (&agent["level"], &agent["state"]),
        (&json!("changes"), &json!("ready")),
        "{agent}"
    );
    // The next question is answered.
    say(&saraa, &space, "@bat-agent Where is the total counted?");
    until("the answer arrives", || {
        let mut posts = of_agents(&saraa, &space).into_iter();
        posts.find(|post| !post["text"].as_str().unwrap().contains("Work on"))
    });
}

/// The folder that a turn of `computer` changes, once it has changed something, and the
/// process of its program.
fn at_work_in_a_copy(computer: &Computer) -> (PathBuf, String) {
    until("the turn works in its copy", || {
        let calls = std::fs::read_dir(bin().join("calls")).ok()?;
        calls.map(|entry| entry.unwrap().path()).find_map(|call| {
            let read = |name: &str| std::fs::read_to_string(call.join(name)).unwrap_or_default();
            let copy = PathBuf::from(read("cwd").trim_end());
            let ours = call.join("begun").exists() && copy.starts_with(computer.data.join("worktrees"));
            ours.then(|| (copy, read("pid").trim_end().to_string()))
        })
    })
}

/// The keys of an object, in the order of the alphabet.
fn keys(value: &Value) -> String {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys.join(" ")
}

/// A path as it stands in the address of the graph tools.
fn encoded(path: &Path) -> String {
    let path = path.to_str().unwrap().chars();
    path.map(|c| match c {
        c if c.is_ascii_alphanumeric() || "-_.~/".contains(c) => c.to_string(),
        c => format!("%{:02X}", c as u32),
    })
    .collect()
}

#[test]
fn an_agent_opens_a_pull_request_where_its_user_lets_it() {
    let bat = Computer::new(None);
    // GitHub, as far as Bat's git knows.
    let there = bin().join("remotes/bat/cart-demo.git");
    std::fs::create_dir_all(&there).unwrap();
    git(&there, &["init", "-q", "--bare", "-b", "main"]);
    git(&bat.repo, &["push", "-q", there.to_str().unwrap(), "main"]);
    git(
        &bat.repo,
        &["remote", "add", "origin", "git@github.com:bat/cart-demo.git"],
    );
    git(&bat.repo, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(
        &bat.repo,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
    );
    let (bat, saraa, id) = joined(bat, "Bat", "participant");
    let space = format!("team/workspaces/{id}");
    level(&bat, &space, "pulls");
    say(&saraa, &space, "@bat-agent Please add the tax.");
    let told = until("the end of the work is told", || {
        let posts = of_agents(&saraa, &space);
        posts.into_iter().find(|post| post["refs"]["work"][0]["files"] == 1)
    });
    assert_eq!(told["refs"]["pull"][0]["number"], 7, "{told}");
    let text = told["text"].as_str().unwrap();
    assert!(text.ends_with("Branch add-tax · 1 file · pull request 7"), "{text}");
    let head = told["refs"]["work"][0]["head"].as_str().unwrap();
    let at_remote = git(&there, &["for-each-ref", "--format=%(refname) %(objectname)"]);
    assert!(
        at_remote.lines().count() == 2 && at_remote.contains(&format!("add-tax {head}")),
        "main and the branch: {at_remote}"
    );
    let calls = std::fs::read_to_string(bin().join("gh-calls")).unwrap();
    let made: Vec<&str> = calls.lines().filter(|call| call.starts_with("pr|create|")).collect();
    assert_eq!(made.len(), 1, "{calls}");
    assert!(
        made[0].contains("|--title=Count the tax|")
            && made[0].contains("|--base=main|")
            && made[0].contains("|--draft|"),
        "{calls}"
    );
    let lane = until("both see it", || {
        let lane = branch(&saraa, &space, "add-tax")?;
        (lane["repos"][0]["pull"]["number"] == 7).then_some(lane)
    });
    assert_eq!(lane["repos"][0]["pull"]["by_name"], "Bat", "{lane}");

    // A person writes the text of the next one. On GitHub the names of this workspace belong
    // to other people.
    let rid = lane["repos"][0]["repo"].as_str().unwrap();
    let made = json!({ "name": "prices", "repos": [rid] });
    let lid = bat.post(&format!("{space}/branches"), made)["branch"].clone();
    let call = |what: &str, body: Value| bat.post(&format!("{space}/branches/{}/{what}", lid.as_str().unwrap()), body);
    until("the branch is begun", || {
        branch(&bat, &space, "prices")?["repos"][0]["line"]
            .is_string()
            .then_some(())
    });
    let copy = call("copy", json!({ "repo": rid }));
    let file = Path::new(copy["worktree"].as_str().unwrap()).join("cart.rs");
    std::fs::write(file, "fn total() {}\nfn prices() {}\n").unwrap();
    call("send", json!({ "repo": rid }));
    let text = "> @saraa-agent: in cents\n@agents did it, @octocat knows `@saraa`.";
    let ask = json!({ "repos": [rid], "title": "Prices for @saraa", "body": text, "draft": true });
    call("pull", ask);
    let asked = until("gh is asked", || {
        let calls = std::fs::read_to_string(bin().join("gh-calls")).unwrap();
        let mut made = calls.lines().filter(|call| call.starts_with("pr|create|"));
        made.nth(1).map(str::to_string)
    });
    assert!(
        asked.contains("|--title=Prices for saraa|")
            && asked.contains("> saraa-agent: in cents agents did it, @octocat knows `@saraa`."),
        "{asked}"
    );
}

#[test]
fn what_an_agent_of_the_board_wrote_for_the_team_is_posted_where_it_may_speak() {
    let (bat, saraa, space) = bat_and_saraa();
    let issue = json!({ "project_id": bat.project(), "title": "Count in cents" });
    let issue = bat.post("board/issues", issue);
    let issue = issue["id"].as_str().unwrap();
    let discuss = |message: &str| {
        let body = json!({ "mode": "discuss", "message": message });
        bat.post(&format!("board/issues/{issue}/run"), body);
        assert_eq!(bat.ended(issue)["run"]["state"], "idle");
    };
    let drafts = || bat.get(&space)["drafts"].as_array().unwrap().len();

    // Off: it waits for the user's click.
    discuss("Is it counted in cents?");
    until("the draft waits", || (drafts() == 1).then_some(()));
    two_looks();
    assert_eq!(of_agents(&saraa, &space), [] as [Value; 0]);

    // The user lets the agent speak: what it writes from now on is posted, and no draft is made.
    level(&bat, &space, "answers");
    discuss("And now?");
    let note = until("the note arrives", || of_agents(&saraa, &space).pop());
    assert_eq!(
        (&note["text"], &note["author"]["name"], &note["author"]["agent"]),
        (&json!("cart.rs counts in cents now."), &json!("Bat"), &json!("codex")),
        "{note}"
    );
    assert_eq!(drafts(), 1);
}
