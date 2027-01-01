//! The two team methods of the board's host: what a team's workspace gives a
//! turn, and what it is told of the runs. Without a workspace nothing changes.

#![cfg(unix)]

mod common;

use argus_board::{
    message_in, Board, Brief, BriefAsk, Call, Host, OwnTurn, ProjectInfo, Recording, Reviewed, TeamAgent, TeamAsk,
    TeamBlock, TeamEvent, TeamRun, TeamTask, Work, TEAM_MAX,
};
use argus_providers::{Answer, ApiAsk, Heard, Providers, Tokens, Use, Worked};
use argus_store::GraphStore;
use common::{default_sigint, until, Bench, TestHost, ANSWER, HANG};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

const MESSAGE: &str = "Message from the developer:";
/// The one line of the board before what the team gives a turn.
const TEAM: &str = "From the team workspace of this project:";

/// A host that has the two team methods as the trait gives them: everything else is
/// the test host's.
struct Plain(Arc<TestHost>);

impl Host for Plain {
    fn store(&self) -> &dyn GraphStore {
        self.0.store()
    }
    fn projects(&self) -> Vec<ProjectInfo> {
        self.0.projects()
    }
    fn data_dir(&self) -> PathBuf {
        self.0.data_dir()
    }
    fn now(&self) -> i64 {
        self.0.now()
    }
    fn codex(&self) -> Option<PathBuf> {
        self.0.codex()
    }
    fn codex_home(&self) -> PathBuf {
        self.0.codex_home()
    }
    fn providers(&self) -> &Providers {
        self.0.providers()
    }
    fn prepare(&self, root: &Path) {
        self.0.prepare(root);
    }
    fn indexing(&self, project: &ProjectInfo, root: &Path) -> bool {
        self.0.indexing(project, root)
    }
    fn brief(&self, ask: &BriefAsk) -> Brief {
        self.0.brief(ask)
    }
    fn codex_starts_graph_tools(&self) -> bool {
        self.0.codex_starts_graph_tools()
    }
    fn codex_options(&self) -> Vec<(String, Value)> {
        self.0.codex_options()
    }
    fn codex_model_reviews(&self) -> bool {
        self.0.codex_model_reviews()
    }
    fn codex_elsewhere(&self) -> Option<String> {
        self.0.codex_elsewhere()
    }
    fn counted(&self, thread: &str) -> Tokens {
        self.0.counted(thread)
    }
    fn mcp_url(&self) -> Option<String> {
        self.0.mcp_url()
    }
    fn ask(&self, ask: ApiAsk, hear: &mut dyn FnMut(Heard)) -> anyhow::Result<Answer> {
        self.0.ask(ask, hear)
    }
    fn work(&self, turn: &OwnTurn, hear: &mut dyn FnMut(Heard)) -> Worked {
        self.0.work(turn, hear)
    }
    fn goes_on(&self, thread: &str, pick: &Use) -> bool {
        self.0.goes_on(thread, pick)
    }
    fn gh(&self) -> Option<PathBuf> {
        self.0.gh()
    }
    fn review(&self, work: &Work) -> Option<Reviewed> {
        self.0.review(work)
    }
    fn recording(&self, project: &ProjectInfo) -> Option<Recording> {
        self.0.recording(project)
    }
}

/// The board `board` as `host` runs it.
struct On<'a> {
    board: &'a Board,
    host: Arc<dyn Host>,
}

impl On<'_> {
    fn call(&self, method: &str, path: &str, body: &Value) -> Value {
        let call = Call {
            method,
            path,
            query: "",
            body,
            local: true,
        };
        let answer = self.board.handle(&self.host, &call);
        answer.unwrap_or_else(|e| panic!("{method} {path}: {e:#}"))
    }

    fn post(&self, path: &str, body: Value) -> Value {
        self.call("POST", path, &body)
    }

    fn issue(&self, title: &str) -> String {
        let issue = self.post("board/issues", json!({ "project_id": "p1", "title": title }));
        issue["id"].as_str().unwrap().to_string()
    }

    fn read(&self, id: &str) -> Value {
        let board = self.call("GET", "board", &Value::Null);
        let mut issues = board["issues"].as_array().unwrap().iter();
        issues.find(|i| i["id"] == id).unwrap().clone()
    }

    fn ended(&self, id: &str) -> Value {
        until("the run ends", || {
            Some(self.read(id)).filter(|i| i["run"]["state"] != "running")
        })
    }

    fn discuss(&self, id: &str, message: &str) -> Value {
        self.post(
            &format!("board/issues/{id}/run"),
            json!({ "mode": "discuss", "message": message }),
        );
        self.ended(id)
    }

    fn choose(&self, id: &str, provider: &str, model: &str) {
        let pick = json!({ "use": { "provider": provider, "model": model, "effort": "high" } });
        self.post(&format!("board/issues/{id}"), pick);
    }

    /// Approve the plan and wait until all of its tasks are done.
    fn work_through(&self, id: &str) -> Value {
        self.post(
            &format!("board/issues/{id}/run"),
            json!({ "mode": "work", "queue": true }),
        );
        until("the queue is done", || {
            let issue = self.read(id);
            (issue["queue"]["state"] == "done" && issue["run"]["state"] != "running").then_some(issue)
        })
    }
}

/// The API of a test answers each question with `text`.
fn api_says(b: &Bench, text: &'static str) {
    *b.host.api.lock().unwrap() = Arc::new(move |_, hear| {
        hear(Heard::Text {
            id: "m1".into(),
            text: text.into(),
        });
        Ok(Answer {
            text: text.into(),
            tokens: Tokens {
                input: 50,
                output: 5,
                ..Tokens::default()
            },
        })
    });
}

/// A plan of three tasks.
fn plan() -> Value {
    let task = |title: &str| json!({ "title": title, "files": [], "done": false });
    json!({ "plan": "1. Do it", "tasks": [task("Keep the entry"), task("Say so"), task("Test it")] })
}

/// A Codex that answers with `text`, written as JSON would have it.
fn says(text: &str) -> String {
    // `printf`, as `echo` of this shell reads the line breaks of the text itself.
    let line = |json: &str| format!("printf '%s\\n' '{json}'\n");
    [
        line(r#"{"type":"thread.started","thread_id":"thread-1"}"#),
        line(r#"{"type":"turn.started"}"#),
        line(&format!(
            r#"{{"type":"item.completed","item":{{"id":"item_1","type":"agent_message","text":"{text}"}}}}"#
        )),
        line(r#"{"type":"turn.completed","usage":{}}"#),
    ]
    .concat()
}

/// The rows of an issue's conversation as they are stored, without the times.
fn stored(b: &Bench, id: &str) -> Vec<String> {
    let records = b.host.store().list_records("issue_item", id, i64::MIN).unwrap();
    records.iter().map(|record| without_times(&record.data)).collect()
}

/// `data` with every `at` and `ms` set to 0.
fn without_times(data: &str) -> String {
    let mut out = String::new();
    let mut rest = data;
    loop {
        let next = ["\"at\":", "\"ms\":"]
            .iter()
            .filter_map(|key| rest.find(key).map(|at| at + key.len()))
            .min();
        let Some(at) = next else {
            return out + rest;
        };
        out += &rest[..at];
        out.push('0');
        rest = rest[at..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
}

fn block(sent: &str, text: &str, count: usize, seq: i64) -> TeamBlock {
    TeamBlock {
        sent: sent.into(),
        text: text.into(),
        count,
        seq,
    }
}

/// What the workspace of a test was asked: the place each question came from.
fn asked_from(b: &Bench) -> Vec<Option<i64>> {
    let asked = b.host.team_asked.lock().unwrap();
    asked.iter().map(|ask| ask.last_seq).collect()
}

fn events(b: &Bench) -> Vec<TeamEvent> {
    std::mem::take(&mut *b.host.team_events.lock().unwrap())
}

/// One conversation with every kind of turn: a thread of Codex that begins and goes
/// on, Claude Code that is told what was said, an API that is given all of it twice,
/// and the tasks of an approved plan. Returns what the programs were given, what the
/// API was asked, and the rows that were stored.
fn record(b: &Bench, host: Arc<dyn Host>) -> (Vec<String>, Vec<String>, Vec<String>) {
    let on = On { board: &b.board, host };
    let id = on.issue("Fix the cache");
    let path = format!("board/issues/{id}");
    on.post(&path, json!({ "body": "It forgets entries." }));
    on.discuss(&id, "Why?");
    on.discuss(&id, "And then?");
    on.choose(&id, "claude", "");
    on.discuss(&id, "Sure?");
    on.choose(&id, "openai", "gpt-6");
    api_says(b, "Yes.");
    on.discuss(&id, "Really?");
    on.discuss(&id, "Good.");
    on.post(&path, json!({ "use": null }));
    on.post(&path, plan());
    on.work_through(&id);
    let given = (1..=b.calls()).map(|n| b.called(n).stdin).collect();
    let asked = b.host.asked.lock().unwrap();
    (
        given,
        asked.iter().map(|ask| ask.prompt.clone()).collect(),
        stored(b, &id),
    )
}

/// A recorded conversation as one text.
fn written(recorded: &(Vec<String>, Vec<String>, Vec<String>)) -> String {
    let parts = [
        ("given to a program", &recorded.0),
        ("asked of the API", &recorded.1),
        ("stored row", &recorded.2),
    ];
    let mut out = String::new();
    for (what, texts) in parts {
        for (n, text) in texts.iter().enumerate() {
            out += &format!("===== {what} {} =====\n{text}\n", n + 1);
        }
    }
    out
}

/// The conversation of [`record`] as Argus 0.7.0 had it: recorded with the code of
/// that version, by the same steps, with a host that had no team methods to have.
const AS_0_7_0: &str = include_str!("recorded/conversation-0.7.0.txt");

#[test]
fn without_a_workspace_every_prompt_and_row_is_as_before() {
    // The host as it was before there were team methods, and one that has them and no workspace.
    let (before, with) = (Bench::new(), Bench::new());
    let plain = record(&before, Arc::new(Plain(before.host.clone())));
    let none = record(&with, with.host.clone());
    assert_eq!(plain.0, none.0, "what the programs are given");
    assert_eq!(plain.1, none.1, "what the API is asked");
    assert_eq!(plain.2, none.2, "the rows that are stored");
    // Byte for byte what the version before gave, asked and stored.
    assert!(written(&plain) == AS_0_7_0, "not as 0.7.0 had it:\n{}", written(&plain));
    assert!(written(&none) == AS_0_7_0);
    assert_eq!((plain.0.len(), plain.1.len()), (6, 2));
    assert!(plain.2.len() > 20, "{:?}", plain.2);
    // As 0.7.0 wrote them.
    assert_eq!(plain.0[1], format!("{MESSAGE}\n\nAnd then?\n"));
    assert!(plain.1[1].ends_with(&format!("{MESSAGE}\n\nGood.\n")));
    for text in plain.0.iter().chain(&plain.1).chain(&plain.2) {
        assert!(!text.contains(TEAM) && !text.contains("\"team\""), "{text}");
        assert!(!text.contains("\"count\"") && !text.contains("\"sent\"") && !text.contains("team_seq"));
    }
    let user: Value = serde_json::from_str(&plain.2[0]).unwrap();
    let keys: Vec<&String> = user.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["seq", "at", "kind", "text", "tool", "args", "output", "ms", "tokens", "ok", "running"]
    );
    // The first never reached its team methods; the second was asked once for each turn.
    assert!(before.host.team_asked.lock().unwrap().is_empty() && events(&before).is_empty());
    assert_eq!(asked_from(&with), [None; 8]);
    assert_eq!(
        events(&with).len(),
        8 + 8 + 3,
        "a start and an end for each run, and three tasks"
    );
}

#[test]
fn a_turn_gets_the_teams_block_once_and_every_later_question_quotes_it() {
    let b = Bench::new();
    let id = b.issue("Fix");
    let third = Arc::new(AtomicBool::new(false));
    let has_third = third.clone();
    *b.host.team.lock().unwrap() = Some(Arc::new(move |ask: &TeamAsk| match ask.last_seq {
        None => Some(block(
            " <<<1 who is here>>>\n",
            "Bat is on feat-x\nSaraa is on main\n",
            2,
            5,
        )),
        Some(5) => Some(block("<<<2 news>>>", "Bat: done", 1, 9)),
        Some(9) if has_third.load(Ordering::SeqCst) => Some(block("<<<3 more>>>", "Saraa: ok", 1, 12)),
        _ => None,
    }));
    // Nothing but a run asks.
    b.items(&id);
    b.read(&id);
    assert_eq!(asked_from(&b), []);

    // The first turn of a thread: the whole picture, behind everything else.
    b.discuss(&id, "Why?");
    let first = b.called(1).stdin;
    assert!(first.starts_with("Issue #1: Fix\n\n"), "{first}");
    assert!(
        first.ends_with(&format!("{MESSAGE}\n\nWhy?\n\n{TEAM}\n\n<<<1 who is here>>>\n")),
        "{first}"
    );
    assert_eq!(
        *b.host.team_asked.lock().unwrap(),
        [TeamAsk {
            project_id: "p1".into(),
            issue_id: id.clone(),
            issue_number: 1,
            branch: String::new(),
            last_seq: None,
        }]
    );
    let talk = b.talk(&id);
    assert_eq!(
        talk[..3],
        ["user: Why?", "team: Bat is on feat-x\nSaraa is on main", "run: discuss"]
    );
    assert_eq!(talk.last().unwrap(), "assistant: All good.");
    // The row as the app gets it, and as it is stored.
    let row = &b.items(&id)[1];
    let keys: Vec<&String> = row.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["seq", "at", "kind", "text", "count", "team_seq", "tool", "args", "output", "ms", "tokens", "ok", "running"]
    );
    assert_eq!(
        (&row["kind"], &row["count"], &row["team_seq"], &row["seq"]),
        (&json!("team"), &json!(2), &json!(5), &json!(2))
    );
    assert_eq!((&row["ok"], &row["running"]), (&json!(true), &json!(false)));
    let kept: Value = serde_json::from_str(&stored(&b, &id)[1]).unwrap();
    assert_eq!(kept["sent"], "<<<1 who is here>>>");

    // The next turn asks from where the first block ended, and gets only what is new.
    b.discuss(&id, "And?");
    let second = b.called(2).stdin;
    assert_eq!(second, format!("{MESSAGE}\n\nAnd?\n\n{TEAM}\n\n<<<2 news>>>\n"));
    assert!(argus_board::is_board_prompt(&second));
    assert_eq!(message_in(&second), Some("And?"), "the developer's words end before it");
    // Nothing new: the turn is what it was without a workspace.
    b.discuss(&id, "More?");
    assert_eq!(b.called(3).stdin, format!("{MESSAGE}\n\nMore?\n"));
    assert_eq!(asked_from(&b), [None, Some(5), Some(9)]);
    let teams = |b: &Bench| b.talk(&id).iter().filter(|row| row.starts_with("team: ")).count();
    assert_eq!(teams(&b), 2);

    // A model that keeps nothing is given the talk, and in it each block where it stood.
    b.choose(&id, "openai", "gpt-6");
    api_says(&b, "Yes.");
    b.discuss(&id, "Sure?");
    let asked = |n: usize| b.host.asked.lock().unwrap()[n].prompt.clone();
    let fourth = asked(0);
    for told in [
        format!("Developer:\nWhy?\n\n{TEAM}\n\n<<<1 who is here>>>\n\nCodex ("),
        format!("Developer:\nAnd?\n\n{TEAM}\n\n<<<2 news>>>\n\nCodex ("),
    ] {
        assert_eq!(fourth.matches(&told).count(), 1, "{told} in {fourth}");
    }
    assert_eq!(fourth.matches(TEAM).count(), 2);
    assert!(fourth.ends_with(&format!("{MESSAGE}\n\nSure?\n")));

    // A block for a question to it stands at the end, and from the next question on in the talk.
    third.store(true, Ordering::SeqCst);
    b.discuss(&id, "Again?");
    let fifth = asked(1);
    assert!(
        fifth.ends_with(&format!("{MESSAGE}\n\nAgain?\n\n{TEAM}\n\n<<<3 more>>>\n")),
        "{fifth}"
    );
    b.discuss(&id, "Last?");
    let sixth = asked(2);
    let quoted = format!("Developer:\nAgain?\n\n{TEAM}\n\n<<<3 more>>>\n\nOpenAI API (gpt-6 · high):\nYes.");
    assert_eq!(sixth.matches(&quoted).count(), 1, "{sixth}");
    assert!(sixth.ends_with(&format!("{MESSAGE}\n\nLast?\n")));
    let talk_of = |prompt: &str| prompt.split("\n</conversation>").next().unwrap().to_string();
    assert!(
        sixth.starts_with(&talk_of(&fifth)),
        "the start stays, for the provider's cache"
    );
    assert_eq!(asked_from(&b), [None, Some(5), Some(9), Some(9), Some(9), Some(12)]);

    // A board that has nothing in memory builds the same from the stored rows, and
    // does not ask for an old turn again.
    let anew = Board::new();
    let on = On {
        board: &anew,
        host: b.host.clone(),
    };
    on.discuss(&id, "Really last?");
    let seventh = asked(3);
    assert!(seventh.starts_with(&talk_of(&sixth)), "{seventh}");
    assert_eq!(seventh.matches(TEAM).count(), 3);
    assert_eq!(asked_from(&b)[6..], [Some(12)]);

    // The thread of Codex has its own two blocks; it is told the one it missed, once.
    on.post(&format!("board/issues/{id}"), json!({ "use": null }));
    on.discuss(&id, "Back?");
    let back = b.called(4).stdin;
    assert_eq!(back.matches(&format!("{TEAM}\n\n<<<3 more>>>")).count(), 1, "{back}");
    assert!(!back.contains("<<<1") && !back.contains("<<<2"), "{back}");
    assert!(back.ends_with(&format!("{MESSAGE}\n\nBack?\n")));
    on.discuss(&id, "And back?");
    assert_eq!(b.called(5).stdin, format!("{MESSAGE}\n\nAnd back?\n"));
    assert_eq!(teams(&b), 3);
    assert_eq!(asked_from(&b).len(), 9, "one question for each turn");
}

/// A turn that fails for want of credit.
const FAILS: &str = "echo '{\"type\":\"thread.started\",\"thread_id\":\"thread-1\"}'\n\
                     echo '{\"type\":\"turn.started\"}'\n\
                     echo '{\"type\":\"turn.failed\",\"error\":{\"message\":\"no credit left\"}}'\nexit 1";

#[test]
fn a_block_nobody_answered_is_asked_for_again() {
    let b = Bench::new();
    let id = b.issue("Fix");
    let seq = Arc::new(AtomicI64::new(5));
    let next = seq.clone();
    *b.host.team.lock().unwrap() = Some(Arc::new(move |ask: &TeamAsk| {
        let seq = next.load(Ordering::SeqCst);
        (ask.last_seq != Some(seq)).then(|| block(&format!("<<<up to {seq}>>>"), "Bat: on it", 1, seq))
    }));
    b.behave(FAILS);
    let failed = b.discuss(&id, "Why?");
    assert_eq!(failed["run"]["state"], "failed");
    assert!(b.talk(&id).contains(&"team: Bat: on it".to_string()));
    // More has come in since. The turn that failed told nobody: the next one starts anew.
    seq.store(7, Ordering::SeqCst);
    b.behave(ANSWER);
    b.discuss(&id, "Again?");
    assert_eq!(asked_from(&b), [None, None]);
    assert!(b.called(2).stdin.ends_with(&format!("{TEAM}\n\n<<<up to 7>>>\n")));
    b.discuss(&id, "And?");
    assert_eq!(asked_from(&b), [None, None, Some(7)]);
    assert_eq!(b.called(3).stdin, format!("{MESSAGE}\n\nAnd?\n"));
    // Whoever is given the talk reads the block of the turn that was answered, and no other.
    b.choose(&id, "openai", "gpt-6");
    api_says(&b, "Yes.");
    b.discuss(&id, "Sure?");
    let whole = b.host.asked.lock().unwrap()[0].prompt.clone();
    assert_eq!(whole.matches(TEAM).count(), 1, "{whole}");
    assert!(whole.contains("<<<up to 7>>>") && !whole.contains("<<<up to 5>>>"));
}

#[test]
fn a_block_without_text_or_too_long_for_a_turn_is_left_out() {
    let b = Bench::new();
    let id = b.issue("Fix");
    let long = "x".repeat(TEAM_MAX + 1);
    for sent in ["", " \n ", &long] {
        let sent = sent.to_string();
        *b.host.team.lock().unwrap() = Some(Arc::new(move |_: &TeamAsk| Some(block(&sent, "Bat: x", 1, 3))));
        b.discuss(&id, "Why?");
    }
    assert_eq!(b.called(2).stdin, format!("{MESSAGE}\n\nWhy?\n"));
    assert_eq!(b.called(3).stdin, format!("{MESSAGE}\n\nWhy?\n"));
    assert!(!b.talk(&id).iter().any(|row| row.starts_with("team:")));
    assert_eq!(asked_from(&b), [None, None, None], "nothing was told");
    // One that just fits goes in whole.
    let fits = "y".repeat(TEAM_MAX);
    let sent = fits.clone();
    *b.host.team.lock().unwrap() = Some(Arc::new(move |_: &TeamAsk| Some(block(&sent, "Bat: x", 1, 3))));
    b.discuss(&id, "Why?");
    assert!(b.called(4).stdin.ends_with(&format!("{TEAM}\n\n{fits}\n")));
}

fn run_of(branch: &str, agent: Option<TeamAgent>, task: Option<(usize, usize)>) -> TeamRun {
    TeamRun {
        project_id: "p1".into(),
        issue_number: 1,
        branch: branch.into(),
        agent,
        task: task.map(|(n, of)| TeamTask { n, of }),
    }
}

#[test]
fn the_tasks_of_an_approved_plan_get_a_block_each_and_the_team_hears_of_every_run() {
    let b = Bench::new();
    let id = b.issue("Fix the cache");
    b.post(&format!("board/issues/{id}"), plan());
    let seq = Arc::new(AtomicI64::new(0));
    let next = seq.clone();
    *b.host.team.lock().unwrap() = Some(Arc::new(move |_: &TeamAsk| {
        let seq = next.fetch_add(1, Ordering::SeqCst) + 1;
        Some(block(&format!("<<<{seq}>>>"), "Bat: x", 1, seq))
    }));
    // Each run leaves one more new file in the worktree, and a word for the team.
    let script = "echo x > \"new-$n.txt\"\n".to_string() + &says(r"Task done.\n\nFor the team: this step is in.");
    b.behave(&script);
    let on = On {
        board: &b.board,
        host: b.host.clone(),
    };
    let done = on.work_through(&id);
    let branch = "argus/1-fix-the-cache";
    assert_eq!(done["branch"], branch);
    for n in 1..=3 {
        let given = b.called(n).stdin;
        assert!(given.ends_with(&format!("\n\n{TEAM}\n\n<<<{n}>>>\n")), "{given}");
        assert!(argus_board::is_board_prompt(&given));
    }
    // The first task is asked for before its worktree is made.
    let asked = b.host.team_asked.lock().unwrap().clone();
    let from: Vec<(&str, Option<i64>)> = asked.iter().map(|ask| (&*ask.branch, ask.last_seq)).collect();
    assert_eq!(from, [("", None), (branch, Some(1)), (branch, Some(2))]);
    let codex = Some(TeamAgent::Codex);
    let mut expected = Vec::new();
    for n in 1..=3 {
        let run = run_of(branch, codex, Some((n, 3)));
        expected.push(TeamEvent::RunStarted { run: run.clone() });
        expected.push(TeamEvent::TaskDone {
            run: run.clone(),
            files: n,
        });
        expected.push(TeamEvent::RunEnded {
            run,
            files: n,
            ok: true,
            note: Some("this step is in.".into()),
        });
    }
    assert_eq!(events(&b), expected);
}

#[test]
fn the_note_for_the_team_is_the_last_paragraph_of_an_answer_that_ended_well() {
    default_sigint();
    let b = Bench::new();
    let id = b.issue("Fix");
    let codex = run_of("", Some(TeamAgent::Codex), None);
    let ended = |ok: bool, note: Option<&str>| {
        let started = TeamEvent::RunStarted { run: codex.clone() };
        let ended = TeamEvent::RunEnded {
            run: codex.clone(),
            files: 0,
            ok,
            note: note.map(String::from),
        };
        vec![started, ended]
    };
    b.behave(&says(
        r"It is in cart.rs.\n\nFor the team: `total()` is the one place for the price now.",
    ));
    b.discuss(&id, "Where?");
    assert_eq!(
        events(&b),
        ended(true, Some("`total()` is the one place for the price now."))
    );
    // In the middle of an answer it is no note.
    b.behave(&says(r"For the team: I looked.\n\nIt is in cart.rs."));
    b.discuss(&id, "Where?");
    assert_eq!(events(&b), ended(true, None));
    // Nor is the last word of a run that failed, or of one that was stopped.
    let fails = says(r"Half way.\n\nFor the team: not done.").replace(
        r#"{"type":"turn.completed","usage":{}}"#,
        r#"{"type":"turn.failed","error":{"message":"no credit left"}}"#,
    );
    b.behave(&(fails + "exit 1\n"));
    assert_eq!(b.discuss(&id, "Where?")["run"]["state"], "failed");
    assert_eq!(events(&b), ended(false, None));
    b.behave(HANG);
    b.run(&id, json!({ "mode": "discuss", "message": "Where?" }));
    b.called(4);
    b.post(&format!("board/issues/{id}/stop"), json!({}));
    b.ended(&id);
    assert_eq!(events(&b), ended(false, None));
    // A model over an API is no agent, and what it writes for the team is a note all the same.
    b.choose(&id, "openai", "gpt-6");
    api_says(&b, "It is in cart.rs.\n\nFor the team: read it there.");
    b.discuss(&id, "Where?");
    let api = run_of("", None, None);
    assert_eq!(
        events(&b),
        [
            TeamEvent::RunStarted { run: api.clone() },
            TeamEvent::RunEnded {
                run: api,
                files: 0,
                ok: true,
                note: Some("read it there.".into()),
            },
        ]
    );
    // The answer itself stays whole in the conversation.
    let said = b.talk(&id);
    assert!(
        said.last().unwrap().ends_with("For the team: read it there."),
        "{said:?}"
    );
}

/// A row as Argus 0.7.0 reads it (`talk.rs` of that version, with its kinds).
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct OldItem {
    seq: i64,
    at: i64,
    kind: OldKind,
    text: String,
    #[serde(flatten)]
    ran: Option<OldRan>,
    tool: Option<String>,
    args: Option<String>,
    output: Option<String>,
    ms: i64,
    tokens: Option<Tokens>,
    ok: bool,
    running: bool,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum OldKind {
    User,
    Assistant,
    Reasoning,
    Tool,
    Error,
    Run,
    Note,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct OldRan {
    #[serde(rename = "use")]
    pick: Use,
    label: String,
    provider: String,
    why: String,
}

#[test]
fn a_version_from_before_reads_the_conversation_without_the_teams_row() {
    let b = Bench::new();
    let id = b.issue("Fix");
    *b.host.team.lock().unwrap() = Some(Arc::new(|_: &TeamAsk| Some(block("<<<1>>>", "Bat: x", 1, 5))));
    b.discuss(&id, "Why?");
    let records = b.host.store().list_records("issue_item", &id, i64::MIN).unwrap();
    // 0.7.0 leaves out a row it cannot read, and reads every other one (`Rows::items`).
    let read: Vec<Option<OldItem>> = records.iter().map(|r| serde_json::from_str(&r.data).ok()).collect();
    let kinds: Vec<Option<&OldKind>> = read.iter().map(|row| row.as_ref().map(|row| &row.kind)).collect();
    assert_eq!(
        kinds,
        [
            Some(&OldKind::User),
            None,
            Some(&OldKind::Run),
            Some(&OldKind::Tool),
            Some(&OldKind::Assistant)
        ]
    );
    // Its numbers go on behind the last row, which is never the team's: the run stands behind it.
    assert_eq!(read.last().unwrap().as_ref().unwrap().seq, 5);
    assert!(read[2].as_ref().unwrap().ran.is_some());
    // What the app is given has every key a row always had: an app from before finds
    // what it looks for, and shows the text of a row whose kind it does not know.
    let row = &b.items(&id)[1];
    for key in [
        "seq", "at", "kind", "text", "tool", "args", "output", "ms", "tokens", "ok", "running",
    ] {
        assert!(row.get(key).is_some(), "{key} is missing");
    }
    assert_eq!((&row["kind"], &row["text"]), (&json!("team"), &json!("Bat: x")));
    assert!(row.get("sent").is_none(), "what the model was told is not shown");
}
