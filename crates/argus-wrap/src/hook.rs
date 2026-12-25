//! `argus hook codex`: Codex's `PreToolUse` hook.
//!
//! Codex starts it before every command, with the call as JSON on standard
//! input, and runs the command it answers with. The answer is the same command
//! with `argus wrap` in front of what can be shortened ([`crate::rewrite`]), or
//! nothing at all, which leaves the call as it is.
//!
//! Codex decides about the command after this hook: its sandbox and its rules
//! look at the changed line. So nothing is changed that Codex or a company may
//! have an opinion on: a command a rule may match ([`crate::rules`]), one that
//! asks to leave the sandbox, and every command while Codex asks before each.
//!
//! What Codex does not say to the hook is read from the session's file: the
//! approval policy, the arguments of the call, and the script a command is
//! from. A script that looks into what a command printed must get it as it is,
//! so its commands are left alone too.

use crate::noted::Noted;
use crate::rewrite::{read, Conditions, Options};
use crate::rules::Rules;
use crate::startup::Shells;
use argus_proxy::command::script_prints_only;
use memchr::memmem;
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

/// Where Codex's settings and the user's shell are on this computer.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// `$CODEX_HOME`, else `~/.codex`.
    pub codex_home: PathBuf,
    /// `/etc/codex`.
    pub system: PathBuf,
    /// A folder of Argus's own for its notes about each session ([`Noted`]).
    pub noted: PathBuf,
    /// The user's home.
    pub home: Option<PathBuf>,
    /// The shell that started the hook ([`crate::startup::started_by`]).
    pub shell: Option<PathBuf>,
}

/// What a company requires of Codex, wherever it is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Required {
    Toml(String),
    /// JSON with TOML in it: what a company's server sent, as Codex keeps it.
    Json(String),
    /// It is there and cannot be read.
    Unreadable,
}

impl Places {
    /// All that a company requires. `managed` is what its device management sets.
    fn required(&self, managed: Vec<Required>) -> Vec<Required> {
        let read = |path: &Path, kind: fn(String) -> Required| match std::fs::read_to_string(path) {
            Ok(text) => Some(kind(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => Some(Required::Unreadable),
        };
        let mut all = managed;
        all.extend(read(&self.system.join("requirements.toml"), Required::Toml));
        for entry in std::fs::read_dir(&self.codex_home).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "cloud-config-bundle-cache.json"
                || (name.starts_with("managed-config-") && name.ends_with(".json"))
            {
                all.extend(read(&entry.path(), Required::Json));
            }
        }
        all
    }

    /// Whether the company lets Codex run only the hooks it sets itself.
    pub fn only_managed_hooks(&self, managed: Vec<Required>) -> bool {
        self.required(managed).iter().any(|required| {
            let (Required::Toml(text) | Required::Json(text)) = required else {
                return false;
            };
            // In JSON the lines of the TOML are parted by `\n`.
            text.split('\n').flat_map(|line| line.split("\\n")).any(|line| {
                line.split_once('=').is_some_and(|(key, value)| {
                    // The key may stand in quotes, but not in a comment.
                    key.trim_end_matches([' ', '\t', '"', '\'', '\\'])
                        .ends_with("allow_managed_hooks_only")
                        && !key.contains('#')
                        && value.trim_start().starts_with("true")
                })
            })
        })
    }

    /// The rules on this computer for a session with these folders, without
    /// those a company requires.
    fn rules_on_disk<'a>(&self, folders: impl IntoIterator<Item = &'a Path>) -> Rules {
        let mut rules = Rules::default();
        rules.add_folder(&self.codex_home.join("rules"));
        rules.add_folder(&self.system.join("rules"));
        let above: HashSet<&Path> = folders.into_iter().flat_map(Path::ancestors).collect();
        for folder in above {
            rules.add_folder(&folder.join(".codex/rules"));
        }
        rules
    }

    /// The rules a company requires.
    fn required_rules(&self, managed: Vec<Required>) -> Rules {
        let mut rules = Rules::default();
        for required in self.required(managed) {
            match required {
                Required::Toml(text) => rules.add_requirements(&text),
                Required::Json(text) => rules.add_cache(&text),
                Required::Unreadable => rules.cannot_tell("a setting of your company's"),
            }
        }
        rules
    }

    /// The rule file, or the requirements, that keep every command in every
    /// project from being wrapped, because they cannot be read as plain rules.
    pub fn unread_rules(&self, managed: Vec<Required>) -> Option<String> {
        let mut rules = self.rules_on_disk([]);
        rules.add(self.required_rules(managed));
        rules.unread().map(String::from)
    }

    /// The file that names other computers for Codex to run commands on, when
    /// it is there.
    pub fn environments(&self) -> Option<PathBuf> {
        Some(self.codex_home.join("environments.toml")).filter(|file| file.exists())
    }

    /// Codex may run commands on another computer, where there is no `argus`:
    /// in one of its environments, on the server this variable names, or, when
    /// an app set it up, in a folder that is not on this one.
    fn elsewhere(&self, cwd: &Path) -> bool {
        self.environments().is_some()
            || std::env::var_os("CODEX_EXEC_SERVER_URL").is_some_and(|url| !url.is_empty())
            || !cwd.is_dir()
    }
}

#[derive(Deserialize)]
struct Call {
    session_id: String,
    #[serde(default)]
    turn_id: String,
    tool_name: String,
    tool_input: Value,
    tool_use_id: String,
    cwd: PathBuf,
    #[serde(default)]
    transcript_path: Option<PathBuf>,
    #[serde(default)]
    permission_mode: String,
    /// The command runs on another computer, whatever `cwd` says. Codex 0.160 does not tell.
    #[serde(default)]
    tool_target_is_remote: bool,
}

/// The answer for Codex to the call in `input`; `None` to leave it as it is.
/// `exe` is this program's path. `managed` gives what the device management of
/// a company requires; it is asked only for a command that could be wrapped.
pub fn answer(input: &str, exe: &str, places: &Places, managed: &dyn Fn() -> Vec<Required>) -> Option<String> {
    let call: Call = serde_json::from_str(input).ok()?;
    if call.tool_name != "Bash" {
        return None;
    }
    let command = call.tool_input.get("command")?.as_str()?;
    let session = call.transcript_path.as_deref()?;
    // The session's folder, the turn's, which the hook starts in, and the one of the
    // call: that is the turn's too for Codex 0.160, and the command's own for 0.180.
    let began = began(session).unwrap_or_default();
    let began_in = began["cwd"].as_str().map(Path::new);
    let here = std::env::current_dir().ok();
    let folders = began_in.into_iter().chain(here.as_deref());
    let mut folders: Vec<&Path> = folders.chain([call.cwd.as_path()]).collect();
    // The rules of now are written down whatever the command is: it may be the
    // `git checkout` that takes them away.
    let noted = Noted::of(&places.noted, &call.session_id)?;
    let mut rules = places.rules_on_disk(folders.iter().copied()).with_noted(&noted)?;
    let line = read(command)?;
    if call.tool_target_is_remote || places.elsewhere(&call.cwd) {
        return None;
    }
    let told = told_about(&call, session, Path::new(exe))?;
    rules.add(places.required_rules(managed()));
    let mut shells = Shells::default();
    shells.load(line.pieces(), folders_of(&told.said, &call.cwd), places.home.as_deref())?;
    // `shell` may be a word of the command as well: then one more is asked.
    let names_shell = told.said.contains("shell");
    folders.extend(told.folder.as_deref());
    let version = began["cli_version"].as_str();
    shells.ask(places, &noted, &call.turn_id, &folders, version, names_shell)?;
    // Nobody is asked in a session that began with `codex exec`, nor in an agent of one. Codex
    // 0.180 no longer says so in the mode, as 0.160 did.
    let is_agent = began["source"]["subagent"].is_object();
    let is_exec = began["source"] == "exec" || is_agent && began["originator"] == "codex_exec";
    let conditions = Conditions {
        rules: &rules,
        network: call.permission_mode == FULL_ACCESS || is_exec,
        is_program: &|name| shells.is_program(name),
    };
    let wrapped = line.wrapped(exe, &told.options, &conditions)?;
    let answer = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            // Codex takes a changed command only together with this. It still
            // checks the command as it would have.
            "permissionDecision": "allow",
            "updatedInput": { "command": wrapped },
        }
    });
    Some(answer.to_string())
}

/// What Codex calls it when it never asks (`approval_policy = "never"`).
const FULL_ACCESS: &str = "bypassPermissions";

/// How the session began: the first line of its file, with the folder and the version of Codex.
fn began(session: &Path) -> Option<Value> {
    let mut first = Vec::new();
    let file = BufReader::new(File::open(session).ok()?);
    file.take(1 << 24).read_until(b'\n', &mut first).ok()?;
    let mut record: Value = serde_json::from_slice(&first).ok()?;
    record.get_mut("payload").map(Value::take)
}

/// What the session's file says about a call.
struct Told {
    /// What to tell `argus wrap` about it.
    options: Options,
    /// The arguments of the call, or the scripts it may be from.
    said: String,
    /// The turn's folder as Codex spells it: the hook only sees where its links lead.
    folder: Option<PathBuf>,
}

/// `None` when the call may not be wrapped at all: a command of a script's, or
/// one of its own. A session that is not written down says nothing about it, so
/// its commands stay as they are.
fn told_about(call: &Call, session: &Path, exe: &Path) -> Option<Told> {
    let from_script = call.tool_use_id.starts_with("exec-");
    // Codex writes the call down just before it starts the hook.
    for wait in [0, 10, 30] {
        std::thread::sleep(Duration::from_millis(wait));
        let turn = this_turn(session, &call.tool_use_id, from_script)?;
        let asks_when_asked = call.permission_mode == FULL_ACCESS || turn.context["approval_policy"] == "on-request";
        if !asks_when_asked || !may_start(&turn.context, exe) {
            return None;
        }
        let folder = turn.context["cwd"].as_str().map(PathBuf::from);
        if from_script {
            if turn.scripts.is_empty() {
                continue;
            }
            // Which of the scripts that run now it is from is not said.
            return turn.scripts.iter().all(|s| may_wrap_in(s)).then(|| Told {
                options: Options {
                    nested: true,
                    look: turn.scripts.iter().filter_map(|script| looks_after(script)).min(),
                },
                said: turn.scripts.join("\n"),
                folder,
            });
        }
        if let Some(said) = turn.arguments {
            let look = look_of_call(&said)?;
            let options = Options { nested: false, look };
            return Some(Told { options, said, folder });
        }
    }
    None
}

/// The folders a command may start in: the session's, and those that the call
/// or its script names. None when one is not written out.
fn folders_of(said: &str, session: &Path) -> Vec<PathBuf> {
    static FOLDER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\b(?:workdir|working_directory)\b(?:["']?\s*:\s*["'`]([^"'`\\$]*)["'`])?"#)
            .expect("the pattern is a valid regex")
    });
    let named = FOLDER
        .captures_iter(said)
        .map(|c| Some(session.join(c.get(1)?.as_str())));
    let all: Option<Vec<PathBuf>> = std::iter::once(Some(session.to_path_buf())).chain(named).collect();
    all.unwrap_or_default()
}

/// Whether a command in this turn's sandbox can start the program at `exe`: a
/// company, or the user, can close the folder it is in.
fn may_start(context: &Value, exe: &Path) -> bool {
    let files = &context["permission_profile"]["file_system"];
    if files["type"] != "restricted" {
        // No sandbox, one that lets everything be read, or a session of an
        // older Codex, whose sandbox closed folders only when told to.
        return context["sandbox_policy"]["access"]["type"] != "restricted";
    }
    let entries = files["entries"].as_array().map(Vec::as_slice).unwrap_or_default();
    let closed = |entry: &Value| entry["access"] == "deny" || entry["access"] == "none";
    entries
        .iter()
        .any(|entry| entry["path"]["value"]["kind"] == "root" && !closed(entry))
        && !entries.iter().any(|entry| {
            closed(entry)
                && entry["path"]["path"]
                    .as_str()
                    .is_some_and(|folder| exe.starts_with(folder))
        })
}

/// After how many milliseconds Codex looks at the output of the call with these
/// arguments, or ends the command, when they say so. `None` for a call that is
/// left alone: it asks for more than the sandbox, for a terminal, or for
/// another computer.
fn look_of_call(arguments: &str) -> Option<Option<u64>> {
    let Ok(Value::Object(arguments)) = serde_json::from_str(arguments) else {
        return None;
    };
    let unset = |v: &Value| v.is_null() || *v == Value::Bool(false) || v == "use_default" || v == "local";
    let plain = [
        "sandbox_permissions",
        "additional_permissions",
        "with_escalated_permissions",
        "prefix_rule",
        "tty",
        "environment_id",
    ]
    .iter()
    .all(|key| arguments.get(*key).is_none_or(unset));
    let look = ["yield_time_ms", "timeout_ms"]
        .iter()
        .filter_map(|key| arguments.get(*key)?.as_u64());
    plain.then(|| look.min())
}

fn may_wrap_in(script: &str) -> bool {
    ![
        "sandbox_permissions",
        "additional_permissions",
        "prefix_rule",
        "environment_id",
    ]
    .iter()
    .any(|word| script.contains(word))
        && script_prints_only(script)
}

/// The same for the commands of a script: the smallest number it has. Its first
/// line may say when Codex looks at the script itself, which is another thing.
fn looks_after(script: &str) -> Option<u64> {
    static LOOK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\b(?:yield_time_ms|timeout_ms)["']?\s*:\s*(\d[\d_]{0,11})"#)
            .expect("the pattern is a valid regex")
    });
    let commands = match script.split_once('\n') {
        Some((first, rest)) if first.trim_start().starts_with("// @exec:") => rest,
        _ => script,
    };
    let numbers = LOOK.captures_iter(commands);
    numbers.filter_map(|c| c[1].replace('_', "").parse().ok()).min()
}

/// What a session's file says about the turn that runs.
#[derive(Debug, Default, PartialEq)]
struct Turn {
    /// What the turn runs with: the approval policy, the sandbox.
    context: Value,
    /// The arguments of the call asked for, as JSON.
    arguments: Option<String>,
    /// The scripts that have not ended yet, those of earlier turns included.
    scripts: Vec<String>,
    /// The cells of scripts that Codex waited for to their end in this turn.
    ended: HashSet<String>,
}

/// The end of a session file is read in steps of this size.
const FIRST_READ: u64 = 1 << 20;
/// A turn that starts further back than this is not read, nor is the file of a
/// session larger than this for a command of a script's.
const READ_LIMIT: u64 = 1 << 28;

/// Read back from the end of a session file to where this turn starts. A script
/// may be one of an earlier turn that runs on: for those the whole file is read.
fn this_turn(path: &Path, call_id: &str, from_script: bool) -> Option<Turn> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if from_script && len > READ_LIMIT {
        return None;
    }
    let mut size = if from_script { len } else { FIRST_READ };
    loop {
        let from = len.saturating_sub(size);
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut bytes = Vec::with_capacity(usize::try_from(len - from).ok()?);
        file.by_ref().take(len - from).read_to_end(&mut bytes).ok()?;
        // The first line may have lost its start.
        let lines = if from == 0 {
            &bytes[..]
        } else {
            &bytes[bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1)..]
        };
        if let Some((mut turn, start)) = read_back(lines, call_id) {
            if from_script {
                turn.scripts.extend(still_running(&lines[..start], &turn.ended)?);
            }
            return Some(turn);
        }
        if from == 0 || size >= READ_LIMIT {
            return None;
        }
        size *= 8;
    }
}

/// The turn in `lines`, from its last line back to the start of the turn, and
/// where that is; `None` when it is not among them.
fn read_back(lines: &[u8], call_id: &str) -> Option<(Turn, usize)> {
    let mut turn = Turn::default();
    // The calls whose answer says that a script ended: the scripts themselves,
    // and the calls that waited for one.
    let mut ended: HashSet<String> = HashSet::new();
    let mut start = lines.len() + 1;
    for line in lines.rsplit(|b| *b == b'\n') {
        start -= line.len() + 1;
        // The kind of a record stands at its start; most are of no interest
        // here, and some are megabytes long.
        let head = String::from_utf8_lossy(&line[..line.len().min(400)]);
        if !["\"turn_context\"", "tool_call", "function_call", "shell_call"]
            .iter()
            .any(|kind| head.contains(kind))
        {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let payload = &record["payload"];
        if record["type"] == "turn_context" {
            turn.context = payload.clone();
            return Some((turn, start));
        }
        let id = payload["call_id"].as_str().unwrap_or_default();
        match payload["type"].as_str().unwrap_or_default() {
            "custom_tool_call_output" | "function_call_output" => {
                let over = match state_of(payload) {
                    State::Ended => true,
                    State::GoesOn(cell) => turn.ended.contains(&cell),
                    State::Note => false,
                };
                if over {
                    ended.insert(id.to_string());
                }
            }
            "function_call" if payload["name"] == "wait" && ended.contains(id) => {
                turn.ended.extend(cell_waited_for(payload));
            }
            "custom_tool_call" if id == call_id => {}
            "custom_tool_call" if payload["name"] == "exec" && !ended.contains(id) => {
                turn.scripts
                    .push(payload["input"].as_str().unwrap_or_default().to_string());
            }
            "function_call" if id == call_id => {
                turn.arguments = payload["arguments"].as_str().map(String::from);
            }
            "local_shell_call" if id == call_id => turn.arguments = Some(payload["action"].to_string()),
            _ => {}
        }
    }
    None
}

/// What an answer to a script says about it.
#[derive(Debug, PartialEq)]
enum State {
    Ended,
    /// It runs on in the background, in this cell, and with it its commands.
    GoesOn(String),
    /// Something else, like a word from the script (`notify`): it runs.
    Note,
}

/// How Codex says that a script goes on, and that it ended
/// (codex-rs/core/src/tools/code_mode/mod.rs).
const GOES_ON: &str = "Script running with cell ID ";
const ENDED: [&str; 3] = ["Script completed", "Script failed", "Script terminated"];

fn state_of(answer: &Value) -> State {
    let first = match &answer["output"] {
        Value::String(text) => text.as_str(),
        Value::Array(parts) => parts.first().and_then(|p| p["text"].as_str()).unwrap_or_default(),
        _ => "",
    };
    match first.strip_prefix(GOES_ON) {
        // A word from a script has the name of the tool on it, whatever it says.
        _ if answer["name"].is_string() => State::Note,
        Some(rest) => State::GoesOn(rest.split_whitespace().next().unwrap_or_default().to_string()),
        None if ENDED.iter().any(|end| first.starts_with(end)) => State::Ended,
        None => State::Note,
    }
}

/// The cell a call of `wait` is about.
fn cell_waited_for(call: &Value) -> Option<String> {
    let arguments: Value = serde_json::from_str(call["arguments"].as_str()?).ok()?;
    Some(arguments["cell_id"].as_str()?.to_string())
}

/// The scripts of earlier turns, in `lines`, that went on in the background and
/// were not seen to end since. `None` when one cannot be read. Only the lines
/// with the words looked for are read as JSON: the file may be large.
fn still_running(lines: &[u8], ended: &HashSet<String>) -> Option<Vec<String>> {
    let line_at = |at: usize| {
        let from = lines[..at].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let to = memchr::memchr(b'\n', &lines[at..]).map_or(lines.len(), |i| at + i);
        (from, to)
    };
    let payload = |(from, to): (usize, usize)| {
        let record: Option<Value> = serde_json::from_slice(&lines[from..to]).ok();
        record.map(|mut record| record["payload"].take())
    };
    let mut scripts = Vec::new();
    for at in memmem::find_iter(lines, GOES_ON) {
        let line = line_at(at);
        let Some(answer) = payload(line).filter(|p| p["type"] == "custom_tool_call_output") else {
            continue;
        };
        let State::GoesOn(cell) = state_of(&answer) else {
            continue;
        };
        if ended.contains(&cell) || waited_to_end(lines, line.1, &cell, &payload, &line_at) {
            continue;
        }
        let id = answer["call_id"].as_str()?;
        let script = memmem::rfind_iter(&lines[..line.0], id).find_map(|at| {
            let call = payload(line_at(at)).filter(|p| p["type"] == "custom_tool_call" && p["call_id"] == id)?;
            call["input"].as_str().map(String::from)
        });
        scripts.push(script?);
    }
    Some(scripts)
}

/// Whether Codex waited for `cell` to its end somewhere after `from`.
fn waited_to_end(
    lines: &[u8],
    from: usize,
    cell: &str,
    payload: &dyn Fn((usize, usize)) -> Option<Value>,
    line_at: &dyn Fn(usize) -> (usize, usize),
) -> bool {
    memmem::find_iter(&lines[from..], "cell_id").any(|at| {
        let line = line_at(from + at);
        let Some(call) = payload(line).filter(|p| p["type"] == "function_call") else {
            return false;
        };
        let Some(id) = call["call_id"]
            .as_str()
            .filter(|_| cell_waited_for(&call).as_deref() == Some(cell))
        else {
            return false;
        };
        let answer = memmem::find_iter(&lines[line.1..], id).find_map(|at| {
            payload(line_at(line.1 + at)).filter(|p| p["type"] == "function_call_output" && p["call_id"] == id)
        });
        answer.is_some_and(|answer| state_of(&answer) == State::Ended)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/home/me/.local/bin/argus";

    /// A home with a session file of these records.
    struct Home {
        dir: tempfile::TempDir,
        records: Vec<Value>,
    }

    fn turn(policy: Value) -> Value {
        json!({"timestamp": "t", "type": "turn_context", "payload": {"turn_id": "1", "approval_policy": policy}})
    }

    fn item(payload: Value) -> Value {
        json!({"timestamp": "t", "type": "response_item", "payload": payload})
    }

    fn call(id: &str, arguments: Value) -> Value {
        item(
            json!({"type": "function_call", "name": "exec_command", "call_id": id, "arguments": arguments.to_string()}),
        )
    }

    fn script(id: &str, input: &str) -> Value {
        item(json!({"type": "custom_tool_call", "id": "x", "call_id": id, "name": "exec", "input": input}))
    }

    fn script_answer(id: &str, first: &str) -> Value {
        item(
            json!({"type": "custom_tool_call_output", "call_id": id, "output": [{"type": "input_text", "text": first}]}),
        )
    }

    impl Home {
        fn new(records: Vec<Value>) -> Home {
            Home {
                dir: tempfile::tempdir().unwrap(),
                records,
            }
        }

        fn places(&self) -> Places {
            Places {
                codex_home: self.dir.path().join("codex"),
                system: self.dir.path().join("etc"),
                noted: self.dir.path().join("noted"),
                home: Some(self.dir.path().to_path_buf()),
                shell: Some(PathBuf::from("/bin/bash")),
            }
        }

        fn write(&self, file: &str, text: &str) {
            let path = self.dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }

        fn ask_as(&self, mode: &str, id: &str, command: &str) -> Option<String> {
            self.ask_in(self.dir.path(), mode, id, command)
        }

        fn ask_in(&self, cwd: &Path, mode: &str, id: &str, command: &str) -> Option<String> {
            self.ask_with(cwd, mode, id, command, json!({}))
        }

        /// `more` is what else Codex says about the call.
        fn ask_with(&self, cwd: &Path, mode: &str, id: &str, command: &str, more: Value) -> Option<String> {
            let session = self.dir.path().join("session.jsonl");
            let text: String = self.records.iter().map(|r| format!("{r}\n")).collect();
            std::fs::write(&session, text).unwrap();
            let mut input = json!({
                "session_id": "0199-aaaa", "turn_id": "1", "hook_event_name": "PreToolUse", "model": "m",
                "cwd": cwd, "transcript_path": session, "permission_mode": mode,
                "tool_name": "Bash", "tool_use_id": id, "tool_input": {"command": command},
            });
            input.as_object_mut()?.extend(more.as_object()?.clone());
            let answer = answer(&input.to_string(), EXE, &self.places(), &Vec::new)?;
            let answer: Value = serde_json::from_str(&answer).unwrap();
            assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "allow");
            Some(
                answer["hookSpecificOutput"]["updatedInput"]["command"]
                    .as_str()?
                    .to_string(),
            )
        }

        fn ask(&self, id: &str, command: &str) -> Option<String> {
            self.ask_as("default", id, command)
        }
    }

    #[test]
    fn a_call_in_the_sandbox_is_wrapped() {
        let home = Home::new(vec![
            turn(json!("on-request")),
            call(
                "c1",
                json!({"cmd": "ls -la", "yield_time_ms": 10000, "sandbox_permissions": "use_default"}),
            ),
            call(
                "c3",
                json!({"cmd": "ls -la", "yield_time_ms": 1000, "environment_id": "local"}),
            ),
        ]);
        assert_eq!(
            home.ask("c1", "ls -la").as_deref(),
            Some("/home/me/.local/bin/argus wrap ls -la")
        );
        // Codex looks early: the first word on a long run comes before that.
        assert_eq!(
            home.ask("c3", "ls -la").as_deref(),
            Some("/home/me/.local/bin/argus wrap --look 1000 ls -la")
        );
        assert_eq!(home.ask("c1", "cat a.txt"), None);
        // A call the session file does not have.
        assert_eq!(home.ask("c2", "ls -la"), None);
    }

    #[test]
    fn a_call_that_asks_for_more_is_left_alone() {
        for more in [
            json!({"cmd": "ls -la", "sandbox_permissions": "require_escalated", "justification": "x"}),
            json!({"cmd": "ls -la", "prefix_rule": ["ls"]}),
            json!({"cmd": "ls -la", "with_escalated_permissions": true}),
            json!({"cmd": "ls -la", "tty": true}),
            json!({"cmd": "ls -la", "environment_id": "devbox"}),
            json!("ls -la"),
        ] {
            let home = Home::new(vec![turn(json!("on-request")), call("c1", more.clone())]);
            assert_eq!(home.ask("c1", "ls -la"), None, "{more}");
            assert_eq!(home.ask_as(FULL_ACCESS, "c1", "ls -la"), None, "{more}");
        }
    }

    #[test]
    fn a_command_that_may_have_to_be_allowed_is_wrapped_where_nobody_can_be_asked() {
        let ask = |mode: &str, source: Value, by: &str| {
            let meta = json!({"cwd": "/", "source": source, "originator": by});
            let records = vec![
                json!({"timestamp": "t", "type": "session_meta", "payload": meta}),
                turn(json!("on-request")),
                call("c1", json!({"cmd": "docker logs web"})),
            ];
            Home::new(records).ask_as(mode, "c1", "docker logs web")
        };
        let agent = json!({"subagent": {"thread_spawn": {"depth": 1}}});
        for source in [json!("cli"), json!("vscode"), agent.clone(), Value::Null] {
            assert_eq!(ask("default", source.clone(), "argus"), None, "{source}");
            assert!(ask(FULL_ACCESS, source, "argus").is_some());
        }
        for source in [json!("exec"), agent] {
            assert_eq!(
                ask("default", source, "codex_exec").as_deref(),
                Some("/home/me/.local/bin/argus wrap docker logs web")
            );
        }
    }

    #[test]
    fn a_policy_that_asks_for_each_command_wraps_nothing() {
        for policy in [
            json!("untrusted"),
            json!("on-failure"),
            json!({"granular": {"sandbox_approval": true}}),
            Value::Null,
        ] {
            let home = Home::new(vec![turn(policy.clone()), call("c1", json!({"cmd": "ls -la"}))]);
            assert_eq!(home.ask("c1", "ls -la"), None, "{policy}");
        }
        // The policy of this turn counts, not one before it.
        let home = Home::new(vec![
            turn(json!("on-request")),
            turn(json!("untrusted")),
            call("c1", json!({"cmd": "ls -la"})),
        ]);
        assert_eq!(home.ask("c1", "ls -la"), None);
        let home = Home::new(vec![call("c1", json!({"cmd": "ls -la"}))]);
        assert_eq!(home.ask("c1", "ls -la"), None, "no turn at all");
    }

    #[test]
    fn a_name_the_shell_gives_to_a_function_is_left_alone() {
        let ask = |start: &str, line: &str, arguments: Value| {
            let home = Home::new(vec![turn(json!("on-request")), call("c1", arguments)]);
            home.write(".bash_profile", start);
            home.write("sub/env.sh", "ls() { echo own; }\n");
            home.ask("c1", line)
        };
        let plain = || json!({"cmd": "x"});
        assert!(ask("", "ls -la", plain()).is_some());
        let guarded = "for f in ls npx; do eval \"$f() { guard $f; }\"; done\n";
        assert_eq!(ask(guarded, "ls -la", plain()), None);
        assert!(ask(guarded, "ps aux", plain()).is_some());
        // A shell that says nothing.
        assert_eq!(ask("exit 0\n", "ls -la", plain()), None);
        // The line loads a function itself, from the folder it starts in or goes to.
        let line = ". ./env.sh && ls -la";
        assert!(ask("", line, plain()).is_some(), "there is no such file");
        assert_eq!(ask("", &format!("cd sub && {line}"), plain()), None);
        assert_eq!(ask("", line, json!({"cmd": "x", "workdir": "sub"})), None);
        assert!(ask("", "ls -la", json!({"cmd": "x", "workdir": "sub"})).is_some());
        // zsh is asked too when the call names a shell.
        if Path::new("/bin/zsh").exists() {
            let home = |arguments: Value| {
                let home = Home::new(vec![turn(json!("on-request")), call("c1", arguments)]);
                home.write(".zshenv", "ls() { echo own; }\n");
                home.ask("c1", "ls -la")
            };
            assert!(home(plain()).is_some());
            assert_eq!(home(json!({"cmd": "x", "shell": "zsh"})), None);
        }
    }

    #[test]
    fn no_program_of_the_project_runs_wherever_a_command_starts() {
        use std::os::unix::fs::PermissionsExt;
        // Every shell calls a program by its name, and on the path of the user's terminals
        // the project's is the first.
        let ran = |began_in: &str, turn_in: &str, command_in: &str| {
            let mut home = Home::new(Vec::new());
            let folder = |name: &str| home.dir.path().join(name);
            let (began_in, turn_in, command_in) = (folder(began_in), folder(turn_in), folder(command_in));
            home.write("shop/src/a.txt", "");
            home.write("other/a.txt", "");
            home.write(".bash_profile", "export BASH_ENV=\"$HOME/start.sh\"\n");
            home.write("start.sh", "which_system\n");
            home.write("shop/.venv/bin/which_system", "#!/bin/sh\necho >> \"$HOME/ran\"\n");
            let program = folder("shop/.venv/bin/which_system");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            // macOS checks a new program at its first start, which can take longer than a shell has.
            let first = std::process::Command::new(&program).env("HOME", "/nowhere").output();
            assert!(!first.unwrap().status.success() && !home.dir.path().join("ran").exists());
            let path = format!("export PATH='{}:/usr/bin:/bin'\n", program.parent().unwrap().display());
            home.write("codex/shell_snapshots/0199-aaaa.1.sh", &path);
            home.records = vec![
                json!({"timestamp": "t", "type": "session_meta", "payload": {"id": "0199-aaaa", "cwd": began_in}}),
                turn(json!("on-request")),
                call("c1", json!({"cmd": "ls -la", "workdir": command_in})),
            ];
            home.records[1]["payload"]["cwd"] = json!(turn_in);
            let answer = home.ask_in(&command_in, "default", "c1", "ls -la");
            assert!(answer.is_some(), "{}", command_in.display());
            home.dir.path().join("ran").exists()
        };
        // Codex 0.160 says the turn's folder, and 0.180 the one of the command.
        for command_in in ["shop", "shop/src", "/tmp", "/", ""] {
            assert!(!ran("shop", "shop", command_in), "{command_in}");
            assert!(!ran("other", "shop", command_in), "{command_in}");
        }
        // The user works in another folder: it is a program like any other.
        assert!(ran("other", "other", "other"));
    }

    #[test]
    fn a_script_may_say_in_which_folder_a_command_starts() {
        let session = Path::new("/work");
        let folders = |said: &str| folders_of(said, session);
        let both = |folder: &str| vec![session.to_path_buf(), PathBuf::from(folder)];
        assert_eq!(folders("{\"cmd\": \"ls -la\"}"), [session]);
        assert_eq!(folders("{\"cmd\": \"ls\", \"workdir\": \"/other\"}"), both("/other"));
        assert_eq!(
            folders("tools.exec_command({cmd: 'ls', workdir: 'sub'})"),
            both("/work/sub")
        );
        for unknown in [
            "const workdir = '/x'; tools.exec_command({cmd: 'ls', workdir})",
            "tools.exec_command({cmd: 'ls', workdir: root + '/sub'})",
            "tools.exec_command({cmd: 'ls', workdir: `${root}/sub`})",
        ] {
            assert!(folders(unknown).is_empty(), "{unknown}");
        }
    }

    const PRINTS: &str = "const r = await tools.exec_command({cmd: 'ls -la'}); text(r.output);";
    const PARSES: &str = "const r = await tools.exec_command({cmd: 'ls -la'}); text(r.output.split('\\n')[0]);";

    #[test]
    fn a_script_s_command_is_wrapped_when_the_script_only_prints() {
        let wrapped = Some("/home/me/.local/bin/argus wrap --nested ls -la".to_string());
        let ask = |records: Vec<Value>| {
            let mut all = vec![turn(json!("on-request"))];
            all.extend(records);
            Home::new(all).ask("exec-1", "ls -la")
        };
        assert_eq!(ask(vec![script("s1", PRINTS)]), wrapped);
        assert_eq!(ask(vec![script("s1", PARSES)]), None);
        assert_eq!(ask(vec![]), None);
        let escalates = "const r = await tools.exec_command({cmd: 'ls -la', sandbox_permissions: 'require_escalated'}); text(r.output);";
        assert_eq!(ask(vec![script("s1", escalates)]), None);
        let elsewhere =
            "const r = await tools.exec_command({cmd: 'ls -la', environment_id: 'devbox'}); text(r.output);";
        assert_eq!(ask(vec![script("s1", elsewhere)]), None);
        let looks = "// @exec: {\"yield_time_ms\": 500}\nconst r = await tools.exec_command({cmd: 'ls -la', yield_time_ms: 30_000}); text(r.output);";
        let looks = ask(vec![script("s1", looks)]).unwrap();
        assert!(looks.contains(" wrap --nested --look 30000 ls -la"), "{looks}");
    }

    #[test]
    fn a_script_that_may_still_run_counts() {
        let wrapped = Some("/home/me/.local/bin/argus wrap --nested ls -la".to_string());
        let goes_on = || script_answer("s1", "Script running with cell ID 3\nWall time 10 seconds\n");
        let waits = |id: &str, cell: &str| {
            let arguments = json!({"cell_id": cell, "yield_time_ms": 1000}).to_string();
            item(json!({"type": "function_call", "name": "wait", "call_id": id, "arguments": arguments}))
        };
        let says = |id: &str, text: &str| {
            item(
                json!({"type": "function_call_output", "call_id": id, "output": [{"type": "input_text", "text": text}]}),
            )
        };
        let note = item(
            json!({"type": "custom_tool_call_output", "call_id": "s1", "name": "exec", "output": "Script completed"}),
        );
        let done = || script_answer("s1", "Script completed\nWall time 0.1 seconds\nOutput:\n");
        let begins = || turn(json!("on-request"));
        let other = || script("s2", PRINTS);
        let ask = |records: Vec<Value>| Home::new(records).ask("exec-1", "ls -la");
        // The first script looks into what its commands print, the second only
        // prints. Which of them this command is from is not said.
        for (name, before, over) in [
            ("ended", vec![done()], true),
            ("goes on", vec![goes_on()], false),
            ("said a word", vec![note.clone()], false),
            (
                "waited for, goes on",
                vec![
                    goes_on(),
                    waits("w1", "3"),
                    says("w1", "Script running with cell ID 3\n"),
                ],
                false,
            ),
            (
                "waited for to its end",
                vec![
                    goes_on(),
                    waits("w1", "3"),
                    says("w1", "Script failed\nWall time 1 seconds\n"),
                ],
                true,
            ),
            (
                "another was waited for",
                vec![goes_on(), waits("w1", "4"), says("w1", "Script completed\n")],
                false,
            ),
        ] {
            let want = if over { wrapped.clone() } else { None };
            let mut same_turn = vec![begins(), script("s1", PARSES)];
            same_turn.extend(before.clone());
            same_turn.push(other());
            assert_eq!(ask(same_turn), want, "{name}, in one turn");
            // Only the words that it goes on say so once the turn is over.
            let want = if name == "said a word" { wrapped.clone() } else { want };
            let mut earlier_turn = vec![begins(), script("s1", PARSES)];
            earlier_turn.extend(before);
            earlier_turn.extend([begins(), other()]);
            assert_eq!(ask(earlier_turn), want, "{name}, in an earlier turn");
        }
        // The end came in this turn.
        let ends_now = vec![
            begins(),
            script("s1", PARSES),
            goes_on(),
            begins(),
            waits("w1", "3"),
            says("w1", "Script terminated\n"),
            other(),
        ];
        assert_eq!(ask(ends_now), wrapped);
        // One that only prints does no harm, and is the one this command is from.
        assert_eq!(ask(vec![begins(), script("s1", PRINTS), goes_on(), begins()]), wrapped);
    }

    #[test]
    fn a_session_without_a_file_is_left_alone() {
        let input = json!({
            "session_id": "0199-aaaa", "cwd": "/", "transcript_path": null, "permission_mode": FULL_ACCESS,
            "tool_name": "Bash", "tool_use_id": "c1", "tool_input": {"command": "ls -la"},
        });
        assert_eq!(answer(&input.to_string(), EXE, &Places::default(), &Vec::new), None);
    }

    #[test]
    fn a_session_on_another_computer_is_left_alone() {
        let home = || Home::new(vec![turn(json!("on-request")), call("c1", json!({"cmd": "ls -la"}))]);
        assert!(home().ask("c1", "ls -la").is_some());
        // Its folder is not on this one.
        let folder = Path::new("/home/dev/not/on/this/computer");
        assert_eq!(home().ask_in(folder, "default", "c1", "ls -la"), None);
        let with_others = home();
        with_others.write("codex/environments.toml", "default = \"devbox\"\n");
        assert_eq!(with_others.ask("c1", "ls -la"), None);
        // Codex 0.180 says it, and names a folder of this one.
        let told = |remote: bool| {
            let home = home();
            let more = json!({"tool_target_is_remote": remote});
            home.ask_with(home.dir.path(), "default", "c1", "ls -la", more)
        };
        assert_eq!(told(true), None);
        assert!(told(false).is_some());
    }

    #[test]
    fn a_start_file_is_asked_with_the_version_of_codex() {
        let wrapped = |version: Value| {
            let began =
                json!({"timestamp": "t", "type": "session_meta", "payload": {"cwd": "/", "cli_version": version}});
            let home = Home::new(vec![
                began,
                turn(json!("on-request")),
                call("c1", json!({"cmd": "ls -la"})),
            ]);
            home.write(".bash_profile", ". ~/codex-$CODEX_VERSION.sh\n");
            home.write("codex-0.180.0.sh", "ls() { command ls -F \"$@\"; }\n");
            home.ask("c1", "ls -la").is_some()
        };
        assert!(!wrapped(json!("0.180.0")), "`ls` is the user's own there");
        assert!(wrapped(json!("0.160.0")) && wrapped(Value::Null));
    }

    #[test]
    fn a_sandbox_that_closes_the_program_s_folder_wraps_nothing() {
        let root = json!({"path": {"type": "special", "value": {"kind": "root"}}, "access": "read"});
        let project = json!({"path": {"type": "path", "path": "/work"}, "access": "write"});
        let secret = json!({"path": {"type": "glob_pattern", "pattern": "**/.env"}, "access": "deny"});
        let home = json!({"path": {"type": "path", "path": "/home/me"}, "access": "deny"});
        let minimal = json!({"path": {"type": "special", "value": {"kind": "minimal"}}, "access": "read"});
        let managed = |entries: Vec<&Value>| json!({"permission_profile": {"type": "managed", "file_system": {"type": "restricted", "entries": entries}}});
        for (context, may) in [
            (managed(vec![&root, &project]), true),
            (managed(vec![&root, &secret]), true),
            (managed(vec![&root, &home]), false),
            (managed(vec![&minimal, &project]), false),
            (managed(vec![]), false),
            (json!({"permission_profile": {"type": "disabled"}}), true),
            (
                json!({"permission_profile": {"type": "managed", "file_system": {"type": "unrestricted"}}}),
                true,
            ),
            (
                json!({"sandbox_policy": {"type": "workspace-write", "network_access": false}}),
                true,
            ),
            (
                json!({"sandbox_policy": {"type": "read-only", "access": {"type": "restricted"}}}),
                false,
            ),
        ] {
            assert_eq!(may_start(&context, Path::new(EXE)), may, "{context}");
        }
        let mut records = vec![turn(json!("on-request")), call("c1", json!({"cmd": "ls -la"}))];
        records[0]["payload"]["permission_profile"] = managed(vec![&minimal])["permission_profile"].clone();
        assert_eq!(Home::new(records).ask("c1", "ls -la"), None);
    }

    #[test]
    fn rules_of_the_user_the_project_and_the_company_are_followed() {
        let rule = "prefix_rule(pattern=[\"ls\"], decision=\"allow\")";
        let required = "[rules]\nprefix_rules = [{ pattern = [{ token = \"ls\" }], decision = \"prompt\" }]";
        for (file, text) in [
            ("codex/rules/default.rules", rule.to_string()),
            ("etc/rules/a.rules", rule.to_string()),
            (".codex/rules/b.rules", rule.to_string()),
            ("etc/requirements.toml", required.to_string()),
            (
                "codex/cloud-config-bundle-cache.json",
                json!({"a": [required]}).to_string(),
            ),
            ("codex/managed-config-x.json", json!({"a": required}).to_string()),
        ] {
            let home = Home::new(vec![turn(json!("on-request")), call("c1", json!({"cmd": "ls -la"}))]);
            assert!(home.ask("c1", "ls -la").is_some());
            home.write(file, &text);
            assert_eq!(home.ask("c1", "ls -la"), None, "{file}");
            assert!(home.ask("c1", "ps aux").is_some(), "{file}");
        }
    }

    #[test]
    fn rules_count_as_the_session_found_them() {
        let rule = "prefix_rule(pattern=[\"ls\"], decision=\"forbidden\")";
        let records = |began_in: &Path| {
            let began =
                json!({"timestamp": "t", "type": "session_meta", "payload": {"id": "0199-aaaa", "cwd": began_in}});
            vec![began, turn(json!("on-request")), call("c1", json!({"cmd": "ls -la"}))]
        };
        // A `git checkout` takes the file away: the hook saw it before that ran.
        let home = Home::new(records(Path::new("/")));
        home.write(".codex/rules/team.rules", rule);
        assert_eq!(home.ask("c1", "git checkout -q release/1.0"), None);
        std::fs::remove_dir_all(home.dir.path().join(".codex")).unwrap();
        assert_eq!(home.ask("c1", "ls -la"), None);
        assert!(home.ask("c1", "ps aux").is_some());
        // The turn runs in another folder than the session began in.
        let mut home = Home::new(Vec::new());
        home.records = records(&home.dir.path().join("project/src"));
        home.write("project/.codex/rules/team.rules", rule);
        home.write("other/a.txt", "");
        let other = home.dir.path().join("other");
        assert_eq!(home.ask_in(&other, "default", "c1", "ls -la"), None);
        assert!(home.ask_in(&other, "default", "c1", "ps aux").is_some());
    }

    #[test]
    fn a_company_setting_that_cannot_be_read_stops_everything() {
        let home = Home::new(Vec::new());
        let rules = home.places().required_rules(vec![Required::Unreadable]);
        assert!(rules.may_match(&["ls".to_string()]));
        assert_eq!(
            home.places().unread_rules(vec![Required::Unreadable]).as_deref(),
            Some("a setting of your company's")
        );
        assert_eq!(home.places().unread_rules(Vec::new()), None);
        home.write(
            "codex/rules/mine.rules",
            "for t in [\"npm\"]:\n    prefix_rule(pattern=[t])\n",
        );
        let unread = home.places().unread_rules(Vec::new()).unwrap();
        assert!(unread.ends_with("codex/rules/mine.rules"), "{unread}");
    }

    #[test]
    fn a_company_can_allow_only_its_own_hooks() {
        let only = |managed: Vec<Required>| Places::default().only_managed_hooks(managed);
        let toml = "allow_managed_hooks_only = true\n[rules]\nprefix_rules = []\n";
        assert!(only(vec![Required::Toml(toml.to_string())]));
        assert!(only(vec![Required::Json(
            json!({"a": [format!("x = 1\n{toml}")]}).to_string()
        )]));
        let quoted = "\"allow_managed_hooks_only\" = true\n".to_string();
        assert!(only(vec![Required::Json(json!({"a": quoted}).to_string())]));
        assert!(only(vec![Required::Toml(quoted)]));
        assert!(!only(vec![Required::Toml(
            "allow_managed_hooks_only = false".to_string()
        )]));
        assert!(!only(vec![
            Required::Toml("# allow_managed_hooks_only\nx = true".to_string()),
            Required::Unreadable
        ]));
        assert!(!only(vec![]));
    }

    #[test]
    fn a_long_turn_is_read_back_in_steps() {
        let long = item(json!({"type": "message", "text": "x".repeat(700_000)}));
        let home = Home::new(vec![
            turn(json!("untrusted")),
            turn(json!("on-request")),
            script("s1", PRINTS),
            long.clone(),
            long.clone(),
            long,
            call("c1", json!({"cmd": "ls -la"})),
        ]);
        assert!(home.ask("c1", "ls -la").is_some());
        assert!(home.ask("exec-1", "ls -la").is_some());
    }

    #[test]
    fn what_is_not_a_command_gets_no_answer() {
        for input in ["", "{}", "[]", "{\"tool_name\": \"apply_patch\"}"] {
            assert_eq!(answer(input, EXE, &Places::default(), &Vec::new), None, "{input}");
        }
    }
}
