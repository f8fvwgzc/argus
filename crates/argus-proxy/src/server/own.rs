//! What Argus's own agent works with, inside the daemon: the files of its turn, the graph of
//! the code, and commands behind walls.
//!
//! The agent itself is in `argus-agent` and asks a model with the user's own API key. It is
//! started for an issue by the board, and for a team's workspace by the agent of this computer.
//! Its files are here, or at the member's who has the code; the tools are the same, so a turn
//! begins with the same bytes in both cases and the provider has them in its cache.

use super::there::{Behind, Side};
use super::Daemon;
use crate::command::{normalise, purpose, Purpose};
use crate::long::{self, Words};
use crate::shorten::{check_once, CheckDecision, RunStatus};
use argus_board::{RanEnd, WallRun, Walls};
use argus_projects::hands::{self, Hands};
use argus_projects::ProjectInfo;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const ASK_GRAPH: &str = "ask_graph";
pub(super) const RUN_COMMAND: &str = "run_command";
const REPO: &str = "repo";

/// A command is stopped after so many seconds, unless its call gives another number.
const SECONDS: u64 = 120;
const SECONDS_MAX: u64 = 600;
/// How often a command at another computer is asked whether it has to end here.
const LOOK: Duration = Duration::from_millis(200);
/// Tokens of an answer of the graph. Every one of them is read again in each later request.
const GRAPH_TOKENS: usize = 1_500;
const NAMES_FOUND: usize = 12;
/// Bytes of an output that no other way made shorter.
const OUTPUT: usize = 20_000;

/// A repository that a turn on this computer works with.
pub(super) struct Spot {
    /// As the agent reads it.
    pub name: String,
    pub project: ProjectInfo,
    /// Its worktree, or the main folder where it is only read.
    pub folder: PathBuf,
    pub write: bool,
}

/// The tools of one turn.
pub(super) struct Tools<'a> {
    daemon: &'a Daemon,
    at: At,
    /// Only for a turn that changes files, and only where commands can be kept in.
    walls: Option<Walls>,
    listed: Vec<Value>,
}

enum At {
    Here(Vec<Place>),
    There(Arc<Behind>),
}

struct Place {
    name: String,
    folder: PathBuf,
    write: bool,
    hands: Hands,
}

impl<'a> Tools<'a> {
    /// For a turn whose files are on this computer.
    pub(super) fn here(daemon: &'a Daemon, spots: Vec<Spot>) -> Result<Tools<'a>, String> {
        let mut places = Vec::with_capacity(spots.len());
        for spot in spots {
            let against = spot.project.default_branch.as_ref().map(|(_, at)| at.as_str());
            let hands = Hands::own(&spot.project, &spot.folder, against, spot.write)
                .map_err(|error| format!("Argus's agent cannot work in {}: {error:#}.", spot.name))?;
            places.push(Place {
                name: spot.name,
                hands,
                folder: spot.folder,
                write: spot.write,
            });
        }
        let folders = |write: bool| -> Vec<PathBuf> {
            let of_kind = places.iter().filter(|place| place.write == write);
            of_kind.map(|place| place.folder.clone()).collect()
        };
        let (read, write) = (folders(false), folders(true));
        let walls = match write.first() {
            Some(first) if cfg!(target_os = "macos") => Some(walls_for(daemon, first, &read, &write, false)?),
            _ => None,
        };
        let names: Vec<String> = places.iter().map(|place| place.name.clone()).collect();
        let listed = listed(hands::tools(!write.is_empty(), &names), &names, walls.is_some());
        Ok(Tools {
            daemon,
            at: At::Here(places),
            walls,
            listed,
        })
    }

    /// For a turn whose files are at another member's.
    pub(super) fn there(daemon: &'a Daemon, behind: Arc<Behind>) -> Tools<'a> {
        let names: Vec<String> = behind.names().into_iter().map(str::to_string).collect();
        let mut files = behind.tools().to_vec();
        // It stands at the same place as for a turn here.
        files.retain(|tool| tool["name"] != RUN_COMMAND);
        Tools {
            daemon,
            listed: listed(files, &names, behind.runs()),
            at: At::There(behind),
            walls: None,
        }
    }

    fn graph(&self, mut args: Value) -> Result<String, String> {
        let repo = args.as_object_mut().and_then(|args| args.remove(REPO));
        let (tool, mut asked) = question(&args)?;
        match &self.at {
            At::Here(places) => self
                .daemon
                .graph_for_guest(&place(places, repo.as_ref())?.folder, tool, &asked),
            At::There(behind) => {
                if let Some(repo) = repo {
                    asked[REPO] = repo;
                }
                self.daemon.call_from(behind, Side::Graph, tool, asked)
            }
        }
    }

    fn run(&self, args: &Value, stop: &AtomicBool) -> Result<String, String> {
        let (places, walls) = match (&self.at, &self.walls) {
            (At::Here(places), Some(walls)) => (places, walls),
            (At::There(behind), _) if behind.runs() => return self.run_there(behind, args, stop),
            _ => return Err("No command can be run in this turn.".to_string()),
        };
        let at = place(places, args.get(REPO))?;
        if !at.write {
            return Err(only_read(&at.name));
        }
        let said = run_in(walls, &at.folder, args, stop);
        // What it wrote is a part of the turn. One that fails is told by the next call.
        for place in places.iter().filter(|place| place.write) {
            let _ = place.hands.notice();
        }
        said
    }

    /// The same at the other computer. That one ends the command when it hears that the turn is
    /// over, and the stop here does not wait for it.
    fn run_there(&self, behind: &Arc<Behind>, args: &Value, stop: &AtomicBool) -> Result<String, String> {
        let daemon = self.daemon.me.upgrade().ok_or("Argus is closing.")?;
        let (behind, args) = (behind.clone(), args.clone());
        let (tell, said) = channel();
        let asks = std::thread::Builder::new().name("argus-command".to_string());
        let asks = asks.spawn(move || {
            let _ = tell.send(daemon.call_from(&behind, Side::Code, RUN_COMMAND, args));
        });
        asks.map_err(|error| format!("The command could not be started: {error}"))?;
        loop {
            match said.recv_timeout(LOOK) {
                Ok(said) => return said,
                Err(RecvTimeoutError::Timeout) if !stop.load(Ordering::SeqCst) => {}
                Err(_) => return Err("The command was given up.".to_string()),
            }
        }
    }
}

/// The walls for the commands of a turn that works in `folder`. `guest`: one of the agent of
/// another person.
pub(super) fn walls_for(
    daemon: &Daemon,
    folder: &Path,
    read: &[PathBuf],
    write: &[PathBuf],
    guest: bool,
) -> Result<Walls, String> {
    // A command that could reach this daemon could give the agent more rights.
    let address = daemon.address().unwrap_or_default();
    let port = address.rsplit(':').next().and_then(|port| port.parse().ok());
    Walls::new(daemon, folder, read, write, &[port.unwrap_or(daemon.cfg.port)], guest)
}

/// Run what `args` ask for in `folder`. The answer is for the agent: how it ended, and what it
/// printed without what says nothing.
pub(super) fn run_in(walls: &Walls, folder: &Path, args: &Value, stop: &AtomicBool) -> Result<String, String> {
    let command = args["command"].as_str().map(str::trim).unwrap_or_default();
    if command.is_empty() {
        return Err("Say in `command` what to run.".to_string());
    }
    let seconds = args["seconds"].as_u64().unwrap_or(SECONDS).clamp(1, SECONDS_MAX);
    let ran = walls.run(folder, command, Duration::from_secs(seconds), stop)?;
    Ok(told(command, &ran, seconds))
}

impl argus_agent::Bench for Tools<'_> {
    fn tools(&self) -> Vec<Value> {
        self.listed.clone()
    }

    fn narrow(&self, bytes: usize) {
        // The one at another member's computer has its own limit. What is too long is cut here.
        if let At::Here(places) = &self.at {
            places.iter().for_each(|place| place.hands.narrow(bytes));
        }
    }

    fn call(&self, tool: &str, args: &Value, stop: &AtomicBool) -> Result<String, String> {
        match (tool, &self.at) {
            (ASK_GRAPH, _) => self.graph(args.clone()),
            (RUN_COMMAND, _) => self.run(args, stop),
            (_, At::Here(places)) => {
                let at = place(places, args.get(REPO))?;
                if !at.write && self.changes(tool) {
                    return Err(only_read(&at.name));
                }
                at.hands
                    .call(tool, args, &|path, text| argus_index::withhold(path, text).into_owned())
            }
            (_, At::There(behind)) => self.daemon.call_from(behind, Side::Code, tool, args.clone()),
        }
    }

    fn changes(&self, tool: &str) -> bool {
        let listed = self.listed.iter().find(|listed| listed["name"] == tool);
        listed.is_some_and(|listed| listed["annotations"]["readOnlyHint"] != true)
    }

    fn went_well(&self, tool: &str, answer: &str) -> bool {
        tool != RUN_COMMAND || answer.starts_with(WELL)
    }

    fn shown(&self, tool: &str, args: &Value) -> (String, String) {
        let text = |key: &str| args[key].as_str().unwrap_or_default().trim();
        match tool {
            RUN_COMMAND => ("shell".to_string(), text("command").to_string()),
            ASK_GRAPH => {
                let name = question(args).map_or(ASK_GRAPH, |(tool, _)| tool);
                let words = [text(REPO), text("name"), text("question")];
                let words: Vec<&str> = words.into_iter().filter(|word| !word.is_empty()).collect();
                (name.to_string(), words.join(" "))
            }
            _ => argus_board::step_there(tool, args),
        }
    }
}

fn only_read(name: &str) -> String {
    format!("{name} is only read in this turn. Say in your answer what should be changed there.")
}

/// The place that `repo` names. It can be left out where there is only one.
fn place<'a>(places: &'a [Place], repo: Option<&Value>) -> Result<&'a Place, String> {
    if let [only] = places {
        return Ok(only);
    }
    let named = repo
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .trim_matches('/');
    let which = || {
        let names: Vec<&str> = places.iter().map(|place| place.name.as_str()).collect();
        format!("The repositories of this turn are {}.", names.join(", "))
    };
    if named.is_empty() {
        return Err(format!("Say in `repo` which repository you mean. {}", which()));
    }
    let found = places.iter().find(|place| place.name.eq_ignore_ascii_case(named));
    found.ok_or_else(|| format!("There is no such repository here. {}", which()))
}

/// A tool as MCP lists it. With several `repos` it has an argument that says which one.
fn tool(name: &str, description: &str, mut properties: Value, needed: &[&str], reads: bool, repos: &[String]) -> Value {
    let mut needed = needed.to_vec();
    if repos.len() > 1 {
        properties[REPO] = json!({ "type": "string", "enum": repos, "description": "Which repository" });
        needed.insert(0, REPO);
    }
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": needed },
        "annotations": { "readOnlyHint": reads, "openWorldHint": false },
    })
}

/// The tool that runs a command.
pub(super) fn command_tool(repos: &[String], guest: bool) -> Value {
    let about = "Run a shell command in the folder of the repository: a test, a type check, a build. It has no \
                 internet, and writes only in the repository. A long output is shortened.";
    let about = match guest {
        true => format!("{about} `git` does not work in it."),
        false => about.to_string(),
    };
    tool(
        RUN_COMMAND,
        &about,
        json!({
            "command": { "type": "string" },
            "seconds": {
                "type": "integer",
                "description": "Stop it after so many seconds: 120 when left out, at most 600",
            },
        }),
        &["command"],
        false,
        repos,
    )
}

/// The tools for the files, and those of this module behind them.
fn listed(files: Vec<Value>, repos: &[String], runs: bool) -> Vec<Value> {
    let mut listed = files;
    listed.push(tool(
        ASK_GRAPH,
        "Ask the graph of the code, which knows every definition and who uses it. With `name` and `what`: about one \
         function, class, component, type, table or file. With `question`: the places that fit it.",
        json!({
            "name": { "type": "string", "description": "A name in the code, or the path of a file" },
            "what": {
                "type": "string",
                "enum": ["find", "uses", "impact", "flow", "outline"],
                "description": "find: where it is; uses: what it uses and who uses it; impact: what a change of it \
                                touches; flow: what it calls, step by step; outline: what a file defines",
            },
            "question": { "type": "string", "description": "What you look for, in words" },
        }),
        &[],
        true,
        repos,
    ));
    listed.extend(runs.then(|| command_tool(repos, false)));
    listed
}

/// A call of [`ASK_GRAPH`] as the tool of the graph that answers it.
fn question(args: &Value) -> Result<(&'static str, Value), String> {
    let text = |key: &str| args[key].as_str().map(str::trim).filter(|text| !text.is_empty());
    let Some(name) = text("name") else {
        let question = text("question").ok_or("Give `name` and `what`, or a `question`.")?;
        return Ok((
            "search_code_context",
            json!({ "question": question, "budget": GRAPH_TOKENS }),
        ));
    };
    let about = |key: &str| json!({ key: name, "budget": GRAPH_TOKENS });
    Ok(match text("what").unwrap_or("uses") {
        "find" => ("search_symbols", json!({ "query": name, "limit": NAMES_FOUND })),
        "uses" => ("find_dependencies", about("target")),
        "impact" => ("analyze_change_impact", about("target")),
        "flow" => ("trace_execution_flow", about("symbol")),
        "outline" => ("get_file_outline", about("file")),
        _ => return Err("`what` is find, uses, impact, flow or outline.".to_string()),
    })
}

/// How the answer begins for a command that went well.
const WELL: &str = "exit 0 ";

/// What came of a command, for the agent.
fn told(command: &str, ran: &WallRun, seconds: u64) -> String {
    let took = match ran.took.as_secs() {
        0..=9 => format!("{:.1} s", ran.took.as_secs_f64()),
        whole => format!("{whole} s"),
    };
    let first = match (ran.end, ran.code) {
        (RanEnd::Ended, Some(code)) => format!("exit {code} after {took}"),
        (RanEnd::Ended, None) => format!("ended by a signal after {took}"),
        (RanEnd::TimedOut, _) => format!("stopped: it was not done after {seconds} seconds"),
        (RanEnd::Stopped, _) => format!("stopped after {took}"),
        (RanEnd::DiskFull, _) => format!("stopped after {took}: the disk is almost full"),
    };
    let output = argus_index::withhold("output.txt", &ran.output);
    let output = shorter(command, &output, ran);
    match output.trim_end() {
        "" => format!("{first}, no output"),
        output => format!("{first}\n{output}"),
    }
}

/// The output without what says nothing: the passed tests, the lines of a progress bar, the
/// middle of a long log.
fn shorter(command: &str, output: &str, ran: &WallRun) -> String {
    let whole = ran.end == RanEnd::Ended && ran.left_out == 0;
    let masked = normalise(command).is_none_or(|command| command.exit_masked);
    let status = RunStatus {
        exit: ran.code.filter(|_| !masked),
        running: !whole,
        masked: masked || ran.code.is_none(),
    };
    let clean = argus_filter::normalize_terminal(output);
    match purpose(command) {
        Purpose::Raw => return ends(&clean, ran.left_out),
        Purpose::Check { tool, detail: false } => {
            if let CheckDecision::Shorter(text) = check_once(&tool, &clean, status) {
                return text;
            }
        }
        _ => {}
    }
    if let Some((text, _)) = long::shorten(&clean, Some(Words::of_command(command))) {
        return text;
    }
    ends(&clean, ran.left_out)
}

/// The beginning and the end of an output that is too long, in whole lines where it has some.
fn ends(text: &str, left_out: u64) -> String {
    if text.len() <= OUTPUT && left_out == 0 {
        return text.to_string();
    }
    let first = text.floor_char_boundary(OUTPUT / 3);
    let first = text[..first].rfind('\n').map_or(first, |end| end + 1);
    let last = text
        .ceil_char_boundary(text.len().saturating_sub(OUTPUT - OUTPUT / 3))
        .max(first);
    let last = text[last..].find('\n').map_or(last, |end| last + end + 1);
    let out = (last - first) as u64 + left_out;
    format!(
        "{}[Argus] {out} bytes left out here. To see more, run it again and pick the lines, as with grep.\n{}",
        &text[..first],
        &text[last..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(code: i32, output: &str) -> WallRun {
        WallRun {
            end: RanEnd::Ended,
            code: Some(code),
            output: output.to_string(),
            left_out: 0,
            took: Duration::from_millis(1_240),
        }
    }

    #[test]
    fn a_question_goes_to_the_tool_of_the_graph_that_answers_it() {
        let asked = |args: Value| question(&args).map(|(tool, args)| (tool, args["budget"].as_u64()));
        let budget = Some(GRAPH_TOKENS as u64);
        assert_eq!(
            asked(json!({ "question": "who pays" })),
            Ok(("search_code_context", budget))
        );
        assert_eq!(asked(json!({ "name": "total" })), Ok(("find_dependencies", budget)));
        assert_eq!(
            asked(json!({ "name": "total", "what": "find" })),
            Ok(("search_symbols", None))
        );
        assert_eq!(
            question(&json!({ "name": "a.ts", "what": "outline" })).unwrap().1["file"],
            "a.ts"
        );
        assert!(asked(json!({ "name": "total", "what": "tests" })).is_err());
        assert!(asked(json!({ "what": "find" })).is_err());
        // All that the graph is asked with are tools that it has.
        let known = argus_mcp::tools();
        for what in ["find", "uses", "impact", "flow", "outline"] {
            let (tool, _) = question(&json!({ "name": "x", "what": what })).unwrap();
            assert!(known.iter().any(|known| known.name == tool), "{tool}");
        }
    }

    #[test]
    fn what_a_command_came_to_is_told_in_the_first_line() {
        assert_eq!(told("true", &ran(0, ""), 120), "exit 0 after 1.2 s, no output");
        assert_eq!(told("ls", &ran(1, "ls: x\n"), 120), "exit 1 after 1.2 s\nls: x");
        let late = WallRun {
            end: RanEnd::TimedOut,
            code: None,
            ..ran(0, "waiting\n")
        };
        assert_eq!(
            told("npm start", &late, 30),
            "stopped: it was not done after 30 seconds\nwaiting"
        );
        assert!(told("true", &ran(0, ""), 120).starts_with(WELL));
    }

    #[test]
    fn a_passed_test_run_is_short_and_a_failed_one_keeps_its_failure() {
        let passed: String = (0..300).map(|n| format!("test cart::case_{n} ... ok\n")).collect();
        let end = |failed: usize| {
            let result = if failed == 0 { "ok" } else { "FAILED" };
            format!("\ntest result: {result}. 300 passed; {failed} failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s\n\n")
        };
        let well = format!("running 300 tests\n{passed}{}", end(0));
        let text = told("cargo test", &ran(0, &well), 120);
        assert!(text.starts_with("exit 0 ") && text.contains("300 passed"), "{text}");
        assert!(text.len() < 400, "{text}");
        let failed = format!(
            "running 301 tests\n{passed}test cart::total ... FAILED\n\nfailures:\n\n---- cart::total stdout ----\n\
             thread 'cart::total' panicked at src/cart.rs:9:5:\nassertion `left == right` failed\n  left: 3\n right: 4\n\n\n\
             failures:\n    cart::total\n{}error: test failed, to rerun pass `--lib`\n",
            end(1)
        );
        let text = told("cargo test", &ran(101, &failed), 120);
        for part in [
            "exit 101 ",
            "src/cart.rs",
            "cart::total",
            "left: 3",
            "right: 4",
            "300 passed; 1 failed",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(text.len() < 1_000 && text.contains("ARGUS_RAW=1 in front"), "{text}");
        let whole = told("ARGUS_RAW=1 cargo test", &ran(101, &failed), 120);
        assert!(
            whole.contains("case_299 ... ok") && whole.contains("src/cart.rs:9:5"),
            "{whole}"
        );
    }

    #[test]
    fn a_long_output_keeps_its_beginning_and_its_end() {
        let lines: String = (0..4_000).map(|n| format!("{{\"n\":{n}}}\n")).collect();
        let text = ends(&lines, 0);
        assert!(
            text.len() < OUTPUT + 200 && text.starts_with("{\"n\":0}\n"),
            "{}",
            text.len()
        );
        assert!(text.ends_with("{\"n\":3999}\n") && text.contains("\n[Argus] "));
        // One line without an end, and letters of several bytes.
        let text = ends(&"ä".repeat(OUTPUT), 7);
        assert!(
            text.len() < OUTPUT + 200 && text.contains("bytes left out here"),
            "{}",
            text.len()
        );
        assert_eq!(ends("short\n", 0), "short\n");
    }

    #[test]
    fn a_key_in_an_output_is_not_shown() {
        // In two parts, so that no file of the repository holds a whole key.
        let key = ["sk_", "live_9hK2mVt9LpW4cZb48XsQ7xR2"].concat();
        let output = format!("STRIPE_SECRET_KEY={key}\nPORT=1\n");
        let text = told("env", &ran(0, &output), 120);
        assert!(
            !text.contains("9hK2mVt9LpW4cZb48XsQ7xR2") && text.contains("PORT=1"),
            "{text}"
        );
    }
}
