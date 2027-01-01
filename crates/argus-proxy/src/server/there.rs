//! What a turn of this computer's agent has of a repository that only another member has.
//!
//! The turn's program runs here and reaches the code by two addresses of this daemon:
//! `/mcp/there/<key>/code` for its files and `/mcp/there/<key>/graph` for what the graph over
//! there says of them. Each call goes over the team's link to the other computer, which looks
//! anew whether it may be. The key is made for one run and is gone with it, however the run
//! ends. Nothing of this computer is behind these addresses: no file, no graph, no memory.
//!
//! What cannot be done is an answer for the agent with the reason in it, never a broken
//! connection: it would take a server that fails for one that is gone, and stop asking.
//!
//! The log has the id of the turn, the tool and the time a call took, never what was asked.

use super::own::{command_tool, RUN_COMMAND};
use super::{header, lock, messages, panic_text, respond_json, split_url, Daemon, MCP_SLOW};
use anyhow::{anyhow, Context, Result};
use argus_mate::{NoWork, PlaceThere, ThereAsk, WorkThere};
use argus_team::agents::RepoView;
use argus_team::lanes::Sent;
use argus_team::there::{self, BeginThere, Elsewhere, NoThere};
use argus_team::Team;
use serde_json::{json, Value};
use std::io::Read;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tiny_http::{Method, Request, Response};

/// Before the key in the path of both addresses.
const PATH: &str = "/mcp/there/";
/// The largest message of a program: a file that it writes is in it.
const MESSAGE_MAX: u64 = 8 * 1024 * 1024;
/// For Codex, whose scripts give up waiting after 30 seconds: each look after that is one more
/// request with the whole conversation.
const WAITS: &str = "A script that calls it begins with the line `// @exec: {\"yield_time_ms\": 600000}`, so that \
                     it waits for the end of the command.";
/// How often it is asked whether the other computer ended the turn.
const LOOK: Duration = Duration::from_secs(1);
/// How long the end of a run waits for a change that is still on its way. The link gives a
/// call up sooner than that.
const LAST_CHANGE: Duration = Duration::from_secs(40);
/// The argument that says which repository is meant.
const REPO: &str = "repo";

/// The way to the member who has the repositories. It is the team's; the tests of the daemon
/// put a computer of their own behind it.
pub trait Reach: Send + Sync {
    /// Where the agent can work on this repository, which is not connected here.
    fn elsewhere(&self, repo: &RepoView) -> Option<Elsewhere>;
    fn begin(&self, workspace: &str, ask: &BeginThere) -> Result<there::WorkThere, NoThere>;
    fn call(&self, work: &str, rid: &str, tool: &str, args: &Value) -> Result<String, String>;
    fn end(&self, work: &str, message: &str, well: bool) -> Vec<Sent>;
    /// Why the other computer ended this work before the turn was over.
    fn over(&self, work: &str) -> Option<String>;
    /// The tools for the files there, as `tools/list` gives them.
    fn tools(&self, write: bool, repos: &[String]) -> Vec<Value>;
}

/// The team's own way.
struct ByLink(Arc<Daemon>);

impl Reach for ByLink {
    fn elsewhere(&self, repo: &RepoView) -> Option<Elsewhere> {
        repo.elsewhere.clone()
    }

    fn begin(&self, workspace: &str, ask: &BeginThere) -> Result<there::WorkThere, NoThere> {
        let failed = |error: anyhow::Error| NoThere::Failed(format!("{error:#}"));
        let host = self.0.team_host().map_err(failed)?;
        self.0.team().map_err(failed)?.begin_there(&host, workspace, ask)
    }

    fn call(&self, work: &str, rid: &str, tool: &str, args: &Value) -> Result<String, String> {
        let team = self.0.team().map_err(|error| format!("{error:#}"))?;
        team.call_there(work, rid, tool, args)
    }

    fn end(&self, work: &str, message: &str, well: bool) -> Vec<Sent> {
        let team = self.0.team().ok();
        team.map(|team| team.end_there(work, message, well)).unwrap_or_default()
    }

    fn over(&self, work: &str) -> Option<String> {
        self.0.team_made()?.over_there(work)
    }

    fn tools(&self, write: bool, repos: &[String]) -> Vec<Value> {
        Team::code_tools(write, repos)
    }
}

/// What a turn began at the other computer.
#[derive(Debug, Clone, Default)]
pub(super) struct Began {
    pub work: String,
    /// The repositories by the names the agent reads, in the order they were asked for.
    pub repos: Vec<(String, String)>,
    pub write: bool,
    /// Commands can be run there.
    pub runs: bool,
}

/// What stands behind the two addresses of one run.
pub(super) struct Behind {
    turn: String,
    began: Began,
    /// The tools for the files, as they are listed. Codex begins without a server that takes
    /// longer than a second to say what it has, so nobody is asked for them.
    tools: Vec<Value>,
    changes: Mutex<Changes>,
    done: Condvar,
}

/// The calls that change something and go on now.
#[derive(Default)]
struct Changes {
    going: usize,
    /// The run is over: no other one begins.
    closed: bool,
}

impl Behind {
    pub(super) fn names(&self) -> Vec<&str> {
        self.began.repos.iter().map(|(name, _)| name.as_str()).collect()
    }

    /// The tools for the files, as they are listed, and the one for commands behind them.
    pub(super) fn tools(&self) -> &[Value] {
        &self.tools
    }

    /// Whether commands can be run there.
    pub(super) fn runs(&self) -> bool {
        self.began.runs
    }

    /// The repository of this name.
    fn named(&self, name: &str) -> Option<&(String, String)> {
        let name = name.trim().trim_matches('/');
        let mut repos = self.began.repos.iter();
        repos.find(|(own, _)| own.eq_ignore_ascii_case(name))
    }

    fn which(&self) -> String {
        format!("The repositories of this turn are {}.", self.names().join(", "))
    }

    /// The repository that `args` name, without the name in them. `None` when they name none
    /// and there are several.
    fn asked(&self, args: &mut Value) -> Result<Option<&(String, String)>, String> {
        let named = args.as_object_mut().and_then(|args| args.remove(REPO));
        match named
            .as_ref()
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
        {
            Some(name) => match self.named(name) {
                Some(repo) => Ok(Some(repo)),
                None => Err(format!("There is no such repository here. {}", self.which())),
            },
            None => Ok(self.began.repos.first().filter(|_| self.began.repos.len() == 1)),
        }
    }

    /// Run `change` unless the run is over. The end of the run waits for it: what it wrote is
    /// a part of the turn then, and nothing is written into a folder that is committed.
    fn changing<T>(&self, change: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        {
            let mut changes = lock(&self.changes);
            if changes.closed {
                return Err("This turn is over.".to_string());
            }
            changes.going += 1;
        }
        struct Going<'a>(&'a Behind);
        impl Drop for Going<'_> {
            fn drop(&mut self) {
                lock(&self.0.changes).going -= 1;
                self.0.done.notify_all();
            }
        }
        let _going = Going(self);
        change()
    }

    fn close(&self) {
        let mut changes = lock(&self.changes);
        changes.closed = true;
        let _waited = self
            .done
            .wait_timeout_while(changes, LAST_CHANGE, |changes| changes.going > 0);
    }
}

/// The two addresses of a run. They answer until this is dropped.
pub(super) struct Key<'a> {
    daemon: &'a Daemon,
    key: String,
    behind: Arc<Behind>,
}

impl Key<'_> {
    /// What stands behind them, for an agent in this process.
    pub(super) fn behind(&self) -> Arc<Behind> {
        self.behind.clone()
    }

    /// The addresses, below the one of the daemon's own tools.
    pub(super) fn addresses(&self, mcp: &str) -> argus_board::There {
        let of = |what: &str| format!("{mcp}/there/{}/{what}", self.key);
        argus_board::There {
            code: of("code"),
            graph: of("graph"),
        }
    }
}

impl Drop for Key<'_> {
    fn drop(&mut self) {
        lock(&self.daemon.mate.keys).remove(&self.key);
        self.behind.close();
    }
}

/// 32 hex digits that nobody can guess.
fn new_key() -> Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut bytes))
        .context("this computer gave no random number")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Which of the two addresses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Code,
    Graph,
}

impl Daemon {
    /// Tests put a computer of their own in the place of the other member's.
    #[doc(hidden)]
    pub fn reach_by(&self, other: Arc<dyn Reach>) {
        let _ = self.mate.reach.set(other);
    }

    pub(super) fn reach(&self) -> Result<Arc<dyn Reach>> {
        if let Some(other) = self.mate.reach.get() {
            return Ok(other.clone());
        }
        let daemon = self.me.upgrade().ok_or_else(|| anyhow!("Argus is closing."))?;
        Ok(Arc::new(ByLink(daemon)))
    }

    pub(super) fn begin_at(
        &self,
        turn: &str,
        workspace: &str,
        ask: &ThereAsk,
        names: &dyn Fn(&str) -> String,
    ) -> Result<(Began, WorkThere), NoWork> {
        let reach = self.reach().map_err(|error| NoWork::Failed(format!("{error:#}")))?;
        let begun = reach.begin(
            workspace,
            &BeginThere {
                turn: turn.to_string(),
                lane: ask.branch.clone(),
                repos: ask.repos.clone(),
                write: ask.write,
                limit: Duration::from_secs(ask.seconds),
            },
        );
        let work = begun.map_err(|no| match no {
            NoThere::Busy => NoWork::Busy,
            NoThere::Held => NoWork::Held,
            NoThere::Conflict => NoWork::Conflict,
            NoThere::Closed => NoWork::Closed,
            NoThere::NotOpen => NoWork::NotOpen,
            NoThere::Away => NoWork::Away,
            NoThere::Old => NoWork::Old,
            NoThere::Stopped => NoWork::Stopped,
            NoThere::Failed(why) => NoWork::Failed(why),
        })?;
        let repos = work.places.iter().map(|place| (names(&place.rid), place.rid.clone()));
        let began = Began {
            work: work.id,
            repos: repos.collect(),
            write: ask.write,
            runs: work.runs,
        };
        let places = work.places.into_iter().map(|place| PlaceThere {
            repo: place.rid,
            write: place.write,
            at: place.at,
            moved: place.moved,
            conflict: place.conflict,
        });
        let told = WorkThere {
            name: work.name,
            places: places.collect(),
            cut: work.cut,
            runs: work.runs,
        };
        Ok((began, told))
    }

    /// The addresses of a run, which are of nobody else. `scripts`: its program calls the tools
    /// out of scripts.
    pub(super) fn key_for(&self, turn: &str, began: Began, scripts: bool) -> Result<Key<'_>> {
        let key = new_key()?;
        let names: Vec<String> = began.repos.iter().map(|(name, _)| name.clone()).collect();
        let mut tools = self.reach()?.tools(began.write, &names);
        tools.extend(began.runs.then(|| {
            let mut tool = command_tool(&names, true);
            if scripts {
                let about = tool["description"].as_str().unwrap_or_default();
                tool["description"] = json!(format!("{about} {WAITS}"));
            }
            tool
        }));
        let behind = Arc::new(Behind {
            turn: turn.to_string(),
            tools,
            began,
            changes: Mutex::default(),
            done: Condvar::new(),
        });
        lock(&self.mate.keys).insert(key.clone(), behind.clone());
        Ok(Key {
            daemon: self,
            key,
            behind,
        })
    }

    /// Do `run`, and stop its turn when the other computer ends the work. Gives why with it, also
    /// when the run was over before its turn could be stopped.
    pub(super) fn while_open<T>(&self, turn: &str, work: &str, run: impl FnOnce() -> T) -> (T, Option<String>) {
        let (ended, waits) = channel::<()>();
        std::thread::scope(|scope| {
            // Let go with this closure, also when the run breaks off: the thread waits for it.
            let ended = ended;
            let looks = scope.spawn(move || loop {
                let why = self.reach().ok().and_then(|reach| reach.over(work));
                if why.is_some() {
                    // Again until it is gone: the first time it can be before the program.
                    self.board.stop_visit(turn);
                }
                match waits.recv_timeout(LOOK) {
                    Err(RecvTimeoutError::Timeout) => {}
                    _ => return why,
                }
            });
            let ran = run();
            drop(ended);
            let why = looks.join().unwrap_or_default();
            (
                ran,
                why.or_else(|| self.reach().ok().and_then(|reach| reach.over(work))),
            )
        })
    }

    /// Whether this path is one of the addresses, of a run that goes on or not.
    pub(super) fn is_there(path: &str) -> bool {
        path.starts_with(PATH)
    }

    /// Answer a program at one of the addresses of its run.
    pub(super) fn answer_there(&self, mut request: Request) {
        // The run is on this computer, wherever else the daemon is reached from.
        let here = request.remote_addr().is_some_and(|from| from.ip().is_loopback());
        if let Some(why) = self
            .foreign(&request, false)
            .or((!here).then_some("only this computer may ask here"))
        {
            return respond_json(request, 403, &json!({ "error": why }));
        }
        let url = request.url().to_string();
        let (path, _) = split_url(&url);
        let asked = path.strip_prefix(PATH).and_then(|rest| rest.split_once('/'));
        let side = match asked.map(|(_, side)| side.trim_end_matches('/')) {
            Some("code") => Some(Side::Code),
            Some("graph") => Some(Side::Graph),
            _ => None,
        };
        let behind = asked.and_then(|(key, _)| lock(&self.mate.keys).get(key).cloned());
        let (Some(side), Some(behind)) = (side, behind) else {
            return respond_json(request, 404, &json!({ "error": "there is nothing here" }));
        };
        if *request.method() != Method::Post {
            // No stream is offered, and there is no session to end.
            let _ = request.respond(Response::empty(405));
            return;
        }
        let mut text = String::new();
        let read = request.as_reader().take(MESSAGE_MAX + 1).read_to_string(&mut text);
        if read.is_err() || text.len() as u64 > MESSAGE_MAX {
            return respond_json(
                request,
                400,
                &json!({ "error": "the message cannot be read or is too long" }),
            );
        }
        let wrong =
            |code: i64, why: &str| json!({ "jsonrpc": "2.0", "id": null, "error": { "code": code, "message": why } });
        let Ok(message) = serde_json::from_str::<Value>(&text) else {
            return respond_json(request, 400, &wrong(-32700, "invalid JSON"));
        };
        if message.as_array().is_some_and(Vec::is_empty) {
            return respond_json(request, 200, &wrong(-32600, "an empty batch"));
        }
        let mut answers = messages(&message)
            .iter()
            .filter_map(|message| self.reply_there(&behind, side, message));
        let answer = match message.is_array() {
            true => Some(answers.collect::<Vec<Value>>())
                .filter(|all| !all.is_empty())
                .map(Value::Array),
            false => answers.next(),
        };
        let _ = match answer {
            Some(answer) => {
                let response = Response::from_string(answer.to_string());
                request.respond(match header("Content-Type", "application/json") {
                    Some(kind) => response.with_header(kind),
                    None => response,
                })
            }
            None => request.respond(Response::empty(202)),
        };
    }

    /// The answer to one message of the protocol, `None` for one that has none.
    fn reply_there(&self, behind: &Behind, side: Side, message: &Value) -> Option<Value> {
        let method = message["method"].as_str().unwrap_or_default();
        if method == "tools/call" {
            let params = &message["params"];
            let raw = params["name"].as_str().unwrap_or_default();
            let (text, failed) = match self.call_from(behind, side, raw, argus_mcp::arguments(params)) {
                Ok(text) => (text, false),
                Err(why) => (why, true),
            };
            let result = json!({ "content": [{ "type": "text", "text": text }], "isError": failed });
            return Some(json!({ "jsonrpc": "2.0", "id": message.get("id")?, "result": result }));
        }
        let nothing = &mut |_: &str, _: &Value| Err(anyhow!("there is no such tool"));
        let mut answer = argus_mcp::without_memory(argus_mcp::reply(message, nothing)?);
        match (method, side) {
            ("initialize", _) => {
                let told = answer.pointer_mut("/result/instructions")?;
                *told = json!(match side {
                    Side::Code => about_files(behind),
                    Side::Graph => about_graph(behind, told.as_str().unwrap_or_default()),
                });
            }
            ("tools/list", Side::Code) => answer["result"]["tools"] = json!(behind.tools),
            ("tools/list", Side::Graph) => behind.with_repo(&mut answer["result"]["tools"]),
            _ => {}
        }
        Some(answer)
    }

    /// Do one call at the other computer. An error is a sentence for the agent.
    pub(super) fn call_from(&self, behind: &Behind, side: Side, raw: &str, mut args: Value) -> Result<String, String> {
        let (tool, note, rid, changes) = match side {
            Side::Code => {
                let (tool, changes) = behind.code_tool(raw)?;
                let repo = behind.asked(&mut args)?;
                let (_, rid) =
                    repo.ok_or_else(|| format!("Say in `repo` which repository you mean. {}", behind.which()))?;
                (tool, None, rid, changes)
            }
            Side::Graph => {
                let tool = argus_mcp::tool_name(raw);
                if argus_mcp::MEMORY_TOOLS.contains(&tool.as_str()) {
                    return Err(argus_mcp::MEMORY_CLOSED.trim_end().to_string());
                }
                if !argus_mcp::tools().iter().any(|known| known.name == tool) {
                    return Err("There is no such tool of the graph.".to_string());
                }
                let (repo, note) = behind.of_graph(&mut args)?;
                (format!("graph:{tool}"), note, &repo.1, false)
            }
        };
        let reach = self.reach().map_err(|error| format!("{error:#}"))?;
        let started = Instant::now();
        // No lock is held: the answer can take a minute.
        let ask = || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                reach.call(&behind.began.work, rid, &tool, &args)
            }))
            .unwrap_or_else(|panic| {
                eprintln!(
                    "argus: {} at another computer broke off: {}",
                    behind.turn,
                    panic_text(panic.as_ref())
                );
                Err("Argus could not do this call. Try another way.".to_string())
            })
        };
        // In a statement of its own: what is locked in the head of a `match` stays so to its end.
        let over = lock(&behind.changes).closed;
        let answer = match changes {
            // The end of the run does not wait for a command: the other computer ends it then.
            _ if tool == RUN_COMMAND && over => Err("This turn is over.".to_string()),
            _ if tool == RUN_COMMAND => ask(),
            true => behind.changing(ask),
            false => ask(),
        };
        let took = started.elapsed();
        if took > MCP_SLOW {
            eprintln!(
                "argus: {tool} of {} at another computer took {:.1}s",
                behind.turn,
                took.as_secs_f64()
            );
        }
        answer.map(|text| match note {
            Some(note) => format!("{note}\n{text}"),
            None => text,
        })
    }
}

impl Behind {
    /// The tool for the files that a program means, and whether it changes something. A name
    /// can come with the server's in front.
    fn code_tool(&self, raw: &str) -> Result<(String, bool), String> {
        let name = raw.rsplit(['.', '/', ':']).next().unwrap_or_default();
        let name = name.rsplit("__").next().unwrap_or_default().trim();
        let Some(tool) = self.tools.iter().find(|tool| tool["name"] == name) else {
            let names: Vec<&str> = self.tools.iter().filter_map(|tool| tool["name"].as_str()).collect();
            return Err(format!(
                "There is no such tool in this turn. There are {}.",
                names.join(", ")
            ));
        };
        // One that does not say that it only reads counts as one that writes.
        Ok((name.to_string(), tool["annotations"]["readOnlyHint"] != true))
    }

    /// The tools of the graph as they are, and with several repositories an argument that says
    /// which one is meant, as the tools for the files have it.
    fn with_repo(&self, tools: &mut Value) {
        if self.began.repos.len() < 2 {
            return;
        }
        for schema in tools
            .as_array_mut()
            .into_iter()
            .flatten()
            .map(|tool| &mut tool["inputSchema"])
        {
            schema["properties"][REPO] =
                json!({ "type": "string", "enum": self.names(), "description": "Which repository" });
            if let Some(needed) = schema["required"].as_array_mut() {
                needed.insert(0, json!(REPO));
            }
        }
    }

    /// The repository a question to the graph is about. One that does not say it can have the
    /// name at the beginning of a file's path. Without that it is the first, and the answer
    /// says so.
    fn of_graph(&self, args: &mut Value) -> Result<(&(String, String), Option<String>), String> {
        if let Some(repo) = self.asked(args)? {
            return Ok((repo, None));
        }
        let first = self.began.repos.first().ok_or("This turn has no repository.")?;
        let mut found: Option<&(String, String)> = None;
        let mut two = false;
        each_text(args, &mut |text| {
            let Some((name, rest)) = text.trim().split_once(['/', ':']) else {
                return;
            };
            // `Cart::total` is a symbol, also where a repository is called `cart`.
            let is_name = !rest.is_empty() && !rest.starts_with(':');
            let Some(repo) = self.began.repos.iter().find(|(own, _)| is_name && own == name) else {
                return;
            };
            two |= found.is_some_and(|other| other != repo);
            found = Some(repo);
            *text = rest.trim_start().to_string();
        });
        if two {
            return Err("One question is about one repository. Ask for each of them alone.".to_string());
        }
        Ok(match found {
            Some(repo) => (repo, None),
            None => (
                first,
                Some(format!(
                    "note: this answer is about {}. Say in `repo` which one you mean.",
                    first.0
                )),
            ),
        })
    }
}

/// Hand every text in `value` to `look`, which can change it.
fn each_text(value: &mut Value, look: &mut dyn FnMut(&mut String)) {
    match value {
        Value::String(text) => look(text),
        Value::Array(list) => list.iter_mut().for_each(|one| each_text(one, look)),
        Value::Object(map) => map.values_mut().for_each(|one| each_text(one, look)),
        _ => {}
    }
}

/// How the agent says which of several repositories it means.
fn which_one(behind: &Behind) -> &'static str {
    match behind.began.repos.len() {
        1 => "",
        _ => " Say in `repo` which one you mean.",
    }
}

fn about_files(behind: &Behind) -> String {
    let what = match behind.began.write {
        true => "read, search and change",
        false => "read and search",
    };
    let (repos, which) = (behind.names().join(", "), which_one(behind));
    format!("The files of {repos}, on another member's computer: {what} them with these tools only.{which} Paths begin in the folder of the repository.")
}

/// Words of the graph's own text that are others here: its folder is not this one, and there is
/// no grep.
const HERE: [&str; 2] = ["Code graph of this repository,", "Before the first grep or file read,"];

/// The first call as Codex writes it, for one repository and for several.
const CALL: [&str; 2] = ["({question})", "({repo, question})"];

fn about_graph(behind: &Behind, told: &str) -> String {
    let (graphs, names, first) = match behind.names().as_slice() {
        [one] => ("graph", one.to_string(), CALL[0]),
        all => ("graphs", all.join(", "), CALL[1]),
    };
    let of = format!("Code {graphs} of {names}, on another member's computer,");
    let text = told.replacen(HERE[0], &of, 1).replacen(CALL[0], first, 1);
    let text = text.replacen(HERE[1], "Before the first `search_text` or `read_file`,", 1);
    format!("{text}{}", which_one(behind))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn behind(names: &[&str]) -> Behind {
        let tool = |name: &str, reads: bool| json!({ "name": name, "annotations": { "readOnlyHint": reads } });
        Behind {
            turn: "t_1".into(),
            began: Began {
                work: "x".into(),
                repos: names
                    .iter()
                    .map(|name| (name.to_string(), format!("r_{name}")))
                    .collect(),
                write: true,
                runs: false,
            },
            tools: vec![
                tool("read_file", true),
                tool("write_file", false),
                json!({ "name": "odd" }),
            ],
            changes: Mutex::default(),
            done: Condvar::new(),
        }
    }

    #[test]
    fn a_call_says_which_repository_it_means() {
        let (one, two) = (behind(&["web"]), behind(&["web", "api"]));
        let asked = |of: &Behind, mut args: Value| {
            let repo = of.asked(&mut args).map(|repo| repo.map(|(_, rid)| rid.clone()));
            (repo, args)
        };
        let web = || Ok(Some("r_web".to_string()));
        let path = || json!({ "path": "a.ts" });
        assert_eq!(asked(&one, path()), (web(), path()));
        assert_eq!(asked(&one, json!({ "repo": "Web/", "path": "a.ts" })), (web(), path()));
        assert_eq!(asked(&two, json!({ "repo": "web", "path": "a.ts" })), (web(), path()));
        assert_eq!(asked(&two, path()), (Ok(None), path()));
        let (refused, _) = asked(&two, json!({ "repo": "secret", "path": "a.ts" }));
        assert_eq!(
            refused.unwrap_err(),
            "There is no such repository here. The repositories of this turn are web, api."
        );
    }

    #[test]
    fn a_question_to_the_graph_is_about_one_repository() {
        let two = behind(&["cart", "api"]);
        let ask = |mut args: Value| {
            let found = two.of_graph(&mut args);
            found.map(|(repo, note)| (repo.0.clone(), note.is_some(), args))
        };
        let is = |repo: &str, guessed: bool, args: Value| Ok((repo.to_string(), guessed, args));
        assert_eq!(
            ask(json!({ "file": "api/src/a.ts" })),
            is("api", false, json!({ "file": "src/a.ts" }))
        );
        assert_eq!(
            ask(json!({ "symbol": "api:total" })),
            is("api", false, json!({ "symbol": "total" }))
        );
        assert_eq!(
            ask(json!({ "question": "api: where is the total made?" })),
            is("api", false, json!({ "question": "where is the total made?" }))
        );
        assert_eq!(
            ask(json!({ "file": "src/a.ts", "repo": "api" })),
            is("api", false, json!({ "file": "src/a.ts" }))
        );
        // A symbol of a type is no repository, and an endpoint is none.
        for args in [
            json!({ "symbol": "cart::total" }),
            json!({ "target": "POST /api/orders" }),
            json!({ "file": "src/api/a.ts" }),
        ] {
            assert_eq!(ask(args.clone()), is("cart", true, args));
        }
        assert!(ask(json!({ "symbols": ["api/a.ts", "cart/b.ts"] })).is_err());
        let mut args = json!({ "query": "total" });
        assert_eq!(
            two.of_graph(&mut args).unwrap().1.unwrap(),
            "note: this answer is about cart. Say in `repo` which one you mean."
        );
        // With one there is nothing to choose, and no name to look for.
        let mut args = json!({ "file": "api/a.ts" });
        let one = behind(&["web"]);
        assert_eq!(
            one.of_graph(&mut args).unwrap(),
            (&("web".into(), "r_web".into()), None)
        );
        assert_eq!(args, json!({ "file": "api/a.ts" }));
    }

    #[test]
    fn the_graph_is_told_as_that_of_the_other_computer() {
        let list = || argus_mcp::reply(&json!({ "id": 1, "method": "tools/list" }), &mut |_, _| unreachable!());
        let tools = |of: &Behind| {
            let mut tools = argus_mcp::without_memory(list().unwrap())["result"]["tools"].take();
            of.with_repo(&mut tools);
            tools.as_array().unwrap().clone()
        };
        let (one, two) = (behind(&["web"]), behind(&["web", "api"]));
        for tool in tools(&one) {
            assert!(tool["inputSchema"]["properties"].get("repo").is_none(), "{tool}");
        }
        for tool in tools(&two) {
            let schema = &tool["inputSchema"];
            assert_eq!(schema["properties"]["repo"]["enum"], json!(["web", "api"]), "{tool}");
            assert_eq!(schema["required"][0], "repo", "{tool}");
        }
        for told in [argus_mcp::INSTRUCTIONS, argus_mcp::INSTRUCTIONS_FOR_CODEX] {
            for words in HERE {
                assert!(told.contains(words), "{words}");
            }
            let text = about_graph(&one, told);
            assert!(text.starts_with("Code graph of web, on another member's computer, kept up to date. Before the first `search_text` or `read_file`, and"));
            assert!(!text.contains("`repo`") && !text.contains("grep"), "{text}");
            let text = about_graph(&two, told);
            assert!(text.starts_with("Code graphs of web, api, on another"), "{text}");
            assert!(text.ends_with(" Say in `repo` which one you mean."), "{text}");
            assert!(!text.contains(CALL[0]) && told.contains(CALL[0]) == text.contains(CALL[1]));
        }
        assert!(argus_mcp::INSTRUCTIONS_FOR_CODEX.contains(CALL[0]));
    }

    #[test]
    fn a_tool_is_known_by_its_name_and_by_what_it_does() {
        let of = behind(&["web"]);
        let tool = |raw: &str| of.code_tool(raw).map(|(name, changes)| format!("{name} {changes}"));
        assert_eq!(tool("read_file"), Ok("read_file false".into()));
        assert_eq!(tool("mcp__team_code__write_file"), Ok("write_file true".into()));
        assert_eq!(tool("team_code.odd"), Ok("odd true".into()));
        for raw in ["", "delete_file", "graph:read"] {
            assert!(tool(raw)
                .unwrap_err()
                .ends_with("There are read_file, write_file, odd."));
        }
    }

    /// A run that was stopped while a file is on its way ends after it, and no other follows.
    #[test]
    fn the_end_of_a_run_waits_for_its_last_change() {
        let of = behind(&["web"]);
        let (begun, goes) = channel::<()>();
        let written = Mutex::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let change = of.changing(|| {
                    begun.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(200));
                    *lock(&written) = true;
                    Ok(())
                });
                assert_eq!(change, Ok(()));
            });
            goes.recv().unwrap();
            of.close();
            assert!(*lock(&written));
        });
        assert_eq!(of.changing(|| Ok(())), Err("This turn is over.".to_string()));
    }

    #[test]
    fn a_key_cannot_be_guessed() {
        let (one, two) = (new_key().unwrap(), new_key().unwrap());
        assert!(one != two && one.len() == 32 && one.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}
