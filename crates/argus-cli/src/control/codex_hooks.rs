//! Codex's `hooks.json` (`$CODEX_HOME`, default `~/.codex`): Argus's entry in it.
//!
//! Codex keeps a person's trust in a hook under the hook's place (the file, the event, the number
//! of its group and its own in the group), with a hash of what the hook says
//! (codex-rs/hooks/src/engine/discovery.rs). A hook that gets another place is one it does not
//! trust, and then it stops running it. So every change here is a splice into the text: each other
//! byte stays, and so does the place of each other hook. Where Argus's entry goes and others stand
//! behind it, an empty group stays in its place.

use argus_core::names::BIN;
use argus_proxy::command::pieces;
use argus_wrap::family::quoted;
use serde_json::value::RawValue;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Codex's event before a tool runs, in the file and in the key of its trust.
const EVENT: &str = "PreToolUse";
const EVENT_KEY: &str = "pre_tool_use";
/// Codex waits this long for the hook; it takes a few milliseconds.
const TIMEOUT_SECONDS: u32 = 10;
/// What Codex takes for a hook without a timeout.
const DEFAULT_TIMEOUT: u64 = 600;
/// Holds a place, and does nothing.
const EMPTY_GROUP: &str = r#"{"hooks": []}"#;

/// The number of a hook's group, and its own in the group.
type Place = (usize, usize);

/// The command line of the hook. Whatever goes wrong with it must leave Codex's commands as
/// they are: Codex refuses a command when its hook ends with exit code 2, and that is what an
/// Argus from before this hook ends with.
pub fn command_line(program: &Path) -> String {
    format!("{} hook codex 2>/dev/null || true", quoted(&program.to_string_lossy()))
}

fn group(line: &str) -> Value {
    json!({
        "matcher": "^Bash$",
        "hooks": [{ "type": "command", "command": line, "timeout": TIMEOUT_SECONDS }],
    })
}

/// The program of a line that runs `<program> hook codex`.
fn program_of(line: &str) -> Option<PathBuf> {
    let pieces = pieces(line)?;
    let words: Vec<&str> = pieces.first()?.words.iter().map(String::as_str).collect();
    match words[..] {
        [program, "hook", "codex"] => Some(PathBuf::from(program)),
        _ => None,
    }
}

fn is_named(line: &str, name: &str) -> bool {
    let program = program_of(line);
    let file = program.as_deref().and_then(Path::file_name);
    file.is_some_and(|file| file.to_string_lossy().starts_with(name))
}

/// Whether a hook's command line is Argus's, wherever that program is and whatever version its
/// name has.
pub fn is_ours(line: &str) -> bool {
    is_named(line, BIN)
}

/// Whether a hook's command line is RTK's.
pub fn is_rtk(line: &str) -> bool {
    is_named(line, "rtk")
}

/// The file; an empty one has no hooks.
pub fn parse(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let file: Value = serde_json::from_str(text).map_err(|e| format!("it is not valid JSON ({e})"))?;
    file.is_object()
        .then_some(file)
        .ok_or_else(|| "it is not a JSON object".to_string())
}

/// The hooks Codex runs before a command, each with its place.
fn before_commands(file: &Value) -> Vec<(Place, &Value)> {
    let list = |value: &'_ Value| value.as_array().map(Vec::len).unwrap_or_default();
    let groups = &file["hooks"][EVENT];
    (0..list(groups))
        .flat_map(|g| (0..list(&groups[g]["hooks"])).map(move |h| ((g, h), &groups[g]["hooks"][h])))
        .collect()
}

fn line_of(hook: &Value) -> &str {
    hook["command"].as_str().unwrap_or_default()
}

/// The command lines of the hooks Codex runs before a command.
pub fn lines(file: &Value) -> Vec<&str> {
    before_commands(file)
        .into_iter()
        .map(|(_, hook)| line_of(hook))
        .collect()
}

fn ours(file: &Value) -> Vec<Place> {
    let all = before_commands(file).into_iter();
    all.filter(|(_, hook)| is_ours(line_of(hook)))
        .map(|(place, _)| place)
        .collect()
}

/// A hook that Codex runs around a command, whichever file it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Around {
    pub event: String,
    /// Its command line, else what kind of hook it is.
    pub what: String,
}

/// The events around a command: before it runs, when it needs an approval, after it ran.
pub const AROUND: [&str; 3] = [EVENT, "PermissionRequest", "PostToolUse"];

/// Whether a group with this matcher is for commands: Codex calls their tool "Bash"
/// (codex-rs/hooks/src/engine/matcher.rs).
pub fn is_for_commands(matcher: Option<&str>) -> bool {
    let Some(matcher) = matcher.filter(|m| !m.is_empty() && *m != "*") else {
        return true;
    };
    match matcher.chars().all(|c| c.is_ascii_alphanumeric() || "_|".contains(c)) {
        true => matcher.split('|').any(|tool| tool == "Bash"),
        false => regex::Regex::new(matcher).is_ok_and(|pattern| pattern.is_match("Bash")),
    }
}

/// The hooks around commands in `file` that are not Argus's.
pub fn others(file: &Value) -> Vec<Around> {
    let mut found = Vec::new();
    for event in AROUND {
        let groups = file["hooks"][event].as_array().into_iter().flatten();
        let groups = groups.filter(|group| is_for_commands(group["matcher"].as_str()));
        for hook in groups.filter_map(|group| group["hooks"].as_array()).flatten() {
            let what = hook["command"].as_str().or(hook["type"].as_str()).unwrap_or_default();
            found.push(Around {
                event: event.to_string(),
                what: what.to_string(),
            });
        }
    }
    found.retain(|hook| !is_ours(&hook.what));
    found
}

/// Argus's entry in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub place: Place,
    /// The program it starts.
    pub program: PathBuf,
    /// What Codex keeps of a hook a person trusts.
    pub hash: String,
}

/// Argus's entry in `file`, the first if there are several.
pub fn entry(file: &Value) -> Option<Entry> {
    let place = *ours(file).first()?;
    let group = &file["hooks"][EVENT][place.0];
    let hook = &group["hooks"][place.1];
    Some(Entry {
        place,
        program: program_of(line_of(hook))?,
        hash: codex_hash(group["matcher"].as_str(), hook),
    })
}

/// Codex's hash of a command hook: SHA-256 of what it says, with the defaults filled in, as JSON
/// with its keys in order (`hook_hash` in codex-rs/hooks/src/engine/discovery.rs).
fn codex_hash(matcher: Option<&str>, hook: &Value) -> String {
    let mut says = BTreeMap::from([
        ("type", json!("command")),
        ("command", hook["command"].clone()),
        (
            "timeout",
            json!(hook["timeout"].as_u64().unwrap_or(DEFAULT_TIMEOUT).max(1)),
        ),
        ("async", json!(hook["async"].as_bool().unwrap_or_default())),
    ]);
    // Codex 0.160 knows neither `onFailure` nor `includeWorkspaceRoots`, and Argus's entry has none.
    for key in ["statusMessage", "additionalContextLimit", "onFailure"] {
        says.extend(hook.get(key).filter(|v| !v.is_null()).map(|v| (key, v.clone())));
    }
    if hook["includeWorkspaceRoots"] == true {
        says.insert("includeWorkspaceRoots", json!(true));
    }
    let mut group = BTreeMap::from([("event_name", json!(EVENT_KEY)), ("hooks", json!([says]))]);
    group.extend(matcher.map(|m| ("matcher", json!(m))));
    let digest = ring::digest::digest(&ring::digest::SHA256, json!(group).to_string().as_bytes());
    let hex: String = digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256:{hex}")
}

/// How Codex stands to Argus's entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// It runs the hook.
    Given,
    /// Nobody has trusted a hook in this place.
    Missing,
    /// What was trusted in this place is not what stands there now.
    ForAnother,
    /// The person switched the hook off in Codex.
    SwitchedOff,
}

/// Whether Codex runs `entry` of the hooks.json at `file`, by `[hooks.state]` in its config.toml.
pub fn trust(config: &toml_edit::Table, file: &Path, entry: &Entry) -> Trust {
    let states = config
        .get("hooks")
        .and_then(|hooks| hooks.as_table_like()?.get("state"));
    let Some(states) = states.and_then(|states| states.as_table_like()) else {
        return Trust::Missing;
    };
    let ending = format!(":{EVENT_KEY}:{}:{}", entry.place.0, entry.place.1);
    // Codex writes the path of its folder with the links in it followed, or not.
    let folder = |path: &Path| path.parent().and_then(|dir| dir.canonicalize().ok());
    let is_file = |path: &str| {
        let path = Path::new(path);
        path == file
            || (path.file_name() == file.file_name() && folder(path).is_some_and(|dir| Some(dir) == folder(file)))
    };
    let state = states.iter().find_map(|(key, state)| {
        let path = key.trim().strip_suffix(&ending)?;
        is_file(path).then(|| state.as_table_like())?
    });
    let Some(state) = state else { return Trust::Missing };
    if state.get("enabled").and_then(|on| on.as_bool()) == Some(false) {
        return Trust::SwitchedOff;
    }
    match state.get("trusted_hash").and_then(|hash| hash.as_str()) {
        Some(hash) if hash == entry.hash => Trust::Given,
        Some(_) => Trust::ForAnother,
        None => Trust::Missing,
    }
}

/// hooks.json as Codex 0.180 reads it (`HooksFile` in codex-rs/config/src/hook_config.rs, with what
/// is in codex-rs/protocol/src/hooks.rs). When one thing in it does not fit, Codex runs no hook of
/// the file. An event it does not know is passed over, and so are the newer parts by Codex 0.160.
#[allow(dead_code)] // Only whether a file fits is asked.
mod form {
    use serde::de::{Deserializer, Error};
    use serde::Deserialize;
    use serde_json::{Map, Value};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct HooksFile {
        description: Option<String>,
        #[serde(default)]
        hooks: Events,
    }

    #[derive(Default, Deserialize)]
    #[serde(default, rename_all = "PascalCase")]
    struct Events {
        pre_model_request: Vec<Group>,
        post_model_request: Vec<Group>,
        pre_tool_use: Vec<Group>,
        permission_request: Vec<Group>,
        post_tool_use: Vec<Group>,
        pre_compact: Vec<Group>,
        post_compact: Vec<Group>,
        session_start: Vec<Group>,
        session_end: Vec<Group>,
        user_prompt_submit: Vec<Group>,
        subagent_start: Vec<Group>,
        subagent_stop: Vec<Group>,
        stop: Vec<Group>,
        interrupt: Vec<Group>,
    }

    // With the defaults a list of values stands for an object as well: `[]` for a group.
    #[derive(Deserialize)]
    struct Group {
        #[serde(default)]
        matcher: Option<String>,
        #[serde(default)]
        hooks: Vec<Hook>,
    }

    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
    enum Hook {
        Command {
            command: String,
            #[serde(default, alias = "command_windows")]
            command_windows: Option<String>,
            #[serde(default)]
            timeout: Option<u64>,
            #[serde(default)]
            r#async: bool,
            #[serde(default)]
            status_message: Option<String>,
            #[serde(default)]
            on_failure: Option<OnFailure>,
            #[serde(default)]
            include_workspace_roots: bool,
            #[serde(default)]
            additional_context_limit: Option<usize>,
        },
        McpTool {
            server: String,
            tool: String,
            #[serde(default, deserialize_with = "as_toml")]
            input: Map<String, Value>,
            #[serde(default)]
            timeout: Option<u64>,
            #[serde(default)]
            status_message: Option<String>,
            #[serde(default)]
            on_failure: Option<OnFailure>,
            #[serde(default)]
            include_workspace_roots: bool,
            #[serde(default)]
            additional_context_limit: Option<usize>,
        },
        Prompt {},
        Agent {},
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    enum OnFailure {
        Continue,
        Block,
    }

    /// Codex keeps this as TOML, which has no null and no number above that of an i64.
    fn as_toml<'de, D: Deserializer<'de>>(json: D) -> Result<Map<String, Value>, D::Error> {
        fn is_odd(value: &Value) -> bool {
            match value {
                Value::Null => true,
                Value::Number(n) => n.is_u64() && n.as_i64().is_none(),
                Value::Array(list) => list.iter().any(is_odd),
                Value::Object(map) => map.values().any(is_odd),
                _ => false,
            }
        }
        let input = Map::deserialize(json)?;
        match input.values().any(is_odd) {
            true => Err(Error::custom(
                "MCP hook input must be representable as TOML: it has a null or a number that is too large",
            )),
            false => Ok(input),
        }
    }
}

/// Why Codex refuses the whole file, in the words it uses itself; `text` is that of hooks.json.
pub fn refused(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    let fits = serde_json::from_str::<form::HooksFile>(text);
    fits.err().map(|e| e.to_string())
}

/// `text` (of hooks.json, empty without one) with Argus's entry for `program`; `None` when it has
/// it. An entry that is there keeps its place and gets the new command line. A new one takes the
/// place an earlier one left, else the last.
pub fn with_entry(text: &str, program: &Path) -> Result<Option<String>, String> {
    let line = command_line(program);
    let file = parse(text)?;
    let mut new = if text.trim().is_empty() {
        format!("{:#}\n", json!({ "hooks": { EVENT: [group(&line)] } }))
    } else {
        match ours(&file).first() {
            Some(place) => relined(text, *place, &line)?,
            None => added(text, &line)?,
        }
    };
    // Entries of installs somewhere else, from the last one on: the places before it stay.
    for place in ours(&parse(&new)?).into_iter().skip(1).rev() {
        let (left, moved) = without(&new, place)?;
        if !moved {
            new = left;
        }
    }
    same_others(&file, &parse(&new)?)?;
    Ok((new != text).then_some(new))
}

/// `text` without Argus's entries, and whether hooks of the person's got another place by it: those
/// that stand behind it in its own group. `None` when it has no entry of Argus's.
pub fn without_entry(text: &str) -> Result<Option<(String, bool)>, String> {
    let file = parse(text)?;
    let ours = ours(&file);
    if ours.is_empty() {
        return Ok(None);
    }
    let (mut new, mut any_moved) = (text.to_string(), false);
    for place in ours.into_iter().rev() {
        let (left, moved) = without(&new, place)?;
        new = left;
        any_moved |= moved;
    }
    let left = parse(&new)?;
    if !any_moved {
        same_others(&file, &left)?;
    }
    Ok(Some((new, any_moved)))
}

/// Whether two texts say the same to Codex: groups at the end of a list, lists and objects with
/// nothing in them say nothing.
pub fn same(a: &str, b: &str) -> bool {
    let tidy = |text: &str| {
        let mut file = parse(text).ok()?;
        let top = file.as_object_mut()?;
        if let Some(events) = top.get_mut("hooks").and_then(Value::as_object_mut) {
            for list in events.values_mut().filter_map(Value::as_array_mut) {
                while list.last().is_some_and(is_empty_group) {
                    list.pop();
                }
            }
            events.retain(|_, list| *list != json!([]));
        }
        top.retain(|_, value| *value != json!({}));
        Some(file)
    };
    tidy(a).is_some_and(|a| Some(a) == tidy(b))
}

fn is_empty_group(group: &Value) -> bool {
    *group == json!({ "hooks": [] })
}

/// No change of Argus's may give a hook of the person's another place.
fn same_others(before: &Value, after: &Value) -> Result<(), String> {
    let others = |file| -> Vec<(Place, Value)> {
        let all = before_commands(file).into_iter();
        all.filter(|(_, hook)| !is_ours(line_of(hook)))
            .map(|(place, hook)| (place, hook.clone()))
            .collect()
    };
    (others(before) == others(after))
        .then_some(())
        .ok_or_else(|| "it has a form Argus cannot change without moving other hooks".to_string())
}

// ---- the text -------------------------------------------------------------------------------

/// Where a part of the file stands in its text.
type At = Range<usize>;

fn place_in(text: &str, part: &RawValue) -> At {
    let start = part.get().as_ptr() as usize - text.as_ptr() as usize;
    start..start + part.get().len()
}

/// The object the whole text is, without the white space around it.
fn whole(text: &str) -> Result<At, String> {
    let raw: &RawValue = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(place_in(text, raw))
}

/// The members of the object at `at`, in their order.
fn members(text: &str, at: &At) -> Result<Vec<(String, At)>, String> {
    let all: BTreeMap<String, &RawValue> = serde_json::from_str(&text[at.clone()]).map_err(|e| e.to_string())?;
    let mut all: Vec<(String, At)> = all.into_iter().map(|(name, raw)| (name, place_in(text, raw))).collect();
    all.sort_by_key(|(_, at)| at.start);
    Ok(all)
}

/// The items of the list at `at`.
fn items(text: &str, at: &At) -> Result<Vec<At>, String> {
    let all: Vec<&RawValue> = serde_json::from_str(&text[at.clone()]).map_err(|e| e.to_string())?;
    Ok(all.into_iter().map(|raw| place_in(text, raw)).collect())
}

/// An object or a list of the file: where it is, and where its parts are.
struct Holder {
    at: At,
    names: Vec<String>,
    parts: Vec<At>,
}

impl Holder {
    fn object(text: &str, at: At) -> Result<Holder, String> {
        let (names, parts) = members(text, &at)?.into_iter().unzip();
        Ok(Holder { at, names, parts })
    }

    fn list(text: &str, at: At) -> Result<Holder, String> {
        Ok(Holder {
            parts: items(text, &at)?,
            names: Vec::new(),
            at,
        })
    }

    fn number(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    fn part(&self, name: &str) -> Option<At> {
        self.number(name).map(|n| self.parts[n].clone())
    }

    /// The white space in front of each part: from the last line break on, so that a new part
    /// gets a line of its own where the others have one.
    fn indent<'a>(&self, text: &'a str) -> &'a str {
        let inside = &text[self.at.start + 1..];
        let space = &inside[..inside.len() - inside.trim_start().len()];
        match space.rfind('\n') {
            _ if self.parts.is_empty() => "",
            Some(line) => &space[line - usize::from(space[..line].ends_with('\r'))..],
            None => space,
        }
    }

    /// `text` with one more part at the end: `value`, under `name` in an object.
    fn with(&self, text: &str, name: Option<&str>, value: &Value) -> String {
        let indent = self.indent(text);
        let name = name.map(|name| format!("{}: ", json!(name))).unwrap_or_default();
        let new = format!("{name}{}", written(value, indent));
        match self.parts.last() {
            Some(last) => splice(text, &(last.end..last.end), &format!(",{indent}{new}")),
            None => splice(text, &(self.at.start + 1..self.at.start + 1), &new),
        }
    }

    /// `text` without part `n`, and without one comma beside it.
    fn without(&self, text: &str, n: usize) -> String {
        let end = self.parts[n].end;
        let gone = match n.checked_sub(1) {
            Some(before) => self.parts[before].end..end,
            None => {
                let comma = text[end..].find(',').filter(|_| self.parts.len() > 1);
                self.at.start + 1..end + comma.map_or(0, |at| at + 1)
            }
        };
        splice(text, &gone, "")
    }
}

/// `value` over lines like the parts around it, or in one.
fn written(value: &Value, indent: &str) -> String {
    match indent.contains('\n') {
        true => format!("{value:#}").replace('\n', indent),
        false => value.to_string(),
    }
}

fn splice(text: &str, at: &At, new: &str) -> String {
    format!("{}{new}{}", &text[..at.start], &text[at.end..])
}

/// The parts of the file on the way to its hooks, as far as they are there.
struct Layout {
    file: Holder,
    events: Option<Holder>,
    groups: Option<Holder>,
}

fn layout(text: &str) -> Result<Layout, String> {
    let file = Holder::object(text, whole(text)?)?;
    let events = file.part("hooks").map(|at| Holder::object(text, at)).transpose();
    let events = events.map_err(|_| "hooks is not a JSON object".to_string())?;
    let list = events.as_ref().and_then(|events| events.part(EVENT));
    let groups = list.map(|at| Holder::list(text, at)).transpose();
    let groups = groups.map_err(|_| format!("hooks.{EVENT} is not a list"))?;
    Ok(Layout { file, events, groups })
}

/// The hooks of a group.
fn hooks_in(text: &str, group: &At) -> Result<Holder, String> {
    let list = Holder::object(text, group.clone())?.part("hooks");
    Holder::list(text, list.ok_or("a group has no hooks")?)
}

/// `text` with an entry of Argus's where it has none: in an empty group, else at the end.
fn added(text: &str, line: &str) -> Result<String, String> {
    let at = layout(text)?;
    let new = group(line);
    let (Some(events), groups) = (&at.events, &at.groups) else {
        return Ok(at.file.with(text, Some("hooks"), &json!({ EVENT: [new] })));
    };
    let Some(groups) = groups else {
        return Ok(events.with(text, Some(EVENT), &json!([new])));
    };
    let empty = |at: &&At| serde_json::from_str(&text[(*at).clone()]).is_ok_and(|group| is_empty_group(&group));
    Ok(match groups.parts.iter().find(empty) {
        Some(place) => splice(text, place, &written(&new, groups.indent(text))),
        None => groups.with(text, None, &new),
    })
}

/// `text` with `line` as the command of the hook at `place`.
fn relined(text: &str, (g, h): Place, line: &str) -> Result<String, String> {
    let groups = layout(text)?.groups.ok_or("it has no hooks")?;
    let hook = Holder::object(text, hooks_in(text, &groups.parts[g])?.parts[h].clone())?;
    let command = hook.part("command").ok_or("a hook has no command")?;
    let there: String = serde_json::from_str(&text[command.clone()]).map_err(|e| e.to_string())?;
    Ok(match there == line {
        true => text.to_string(),
        false => splice(text, &command, &json!(line).to_string()),
    })
}

/// `text` without the hook at `place`, and whether hooks behind it in its group move up. A group
/// that was Argus's alone goes, or stays empty when hooks stand behind it.
fn without(text: &str, (g, h): Place) -> Result<(String, bool), String> {
    let at = layout(text)?;
    let (Some(events), Some(groups)) = (&at.events, &at.groups) else {
        return Err("it has no hooks".to_string());
    };
    let hooks = hooks_in(text, &groups.parts[g])?;
    if hooks.parts.len() > 1 {
        return Ok((hooks.without(text, h), h + 1 < hooks.parts.len()));
    }
    let behind = before_commands(&parse(text)?).iter().any(|((other, _), _)| *other > g);
    let new = if behind {
        splice(text, &groups.parts[g], EMPTY_GROUP)
    } else if groups.parts.len() > 1 {
        groups.without(text, g)
    } else if let Some(n) = events.number(EVENT).filter(|_| events.parts.len() > 1) {
        events.without(text, n)
    } else {
        at.file.without(text, at.file.number("hooks").ok_or("it has no hooks")?)
    };
    Ok((new, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = "/Users/dev/.local/bin/argus";
    const LINE: &str = "/Users/dev/.local/bin/argus hook codex 2>/dev/null || true";

    fn on(text: &str) -> String {
        with_entry(text, Path::new(PROGRAM)).unwrap().unwrap()
    }

    fn off(text: &str) -> String {
        let (left, moved) = without_entry(text).unwrap().unwrap();
        assert!(!moved);
        left
    }

    /// The hooks before a command, each as `group:number line`.
    fn places(text: &str) -> Vec<String> {
        let file = parse(text).unwrap();
        let all = before_commands(&file).into_iter();
        all.map(|((g, h), hook)| format!("{g}:{h} {}", line_of(hook))).collect()
    }

    fn hook(line: &str) -> Value {
        json!({ "type": "command", "command": line })
    }

    #[test]
    fn a_new_file_has_one_hook() {
        let text = on("");
        assert_eq!(
            parse(&text).unwrap(),
            json!({"hooks": {"PreToolUse": [{"matcher": "^Bash$", "hooks": [{
                "type": "command",
                "command": LINE,
                "timeout": 10,
            }]}]}})
        );
        assert_eq!(with_entry(&text, Path::new(PROGRAM)), Ok(None));
        assert_eq!(parse(&off(&text)).unwrap(), json!({}));
        assert_eq!(without_entry(""), Ok(None));
        assert_eq!(without_entry(r#"{"hooks": {"Stop": []}}"#), Ok(None));
    }

    #[test]
    fn the_hash_is_the_one_codex_keeps() {
        // What Codex 0.160 itself gives these hooks (`hooks/list` of its app-server).
        let hash = |text: &str| entry(&parse(text).unwrap()).unwrap().hash;
        assert_eq!(
            hash(&on("")),
            "sha256:7db8ea0fc32f88b62bdc4cac6e63f293be289060c525dbaaeba76c1a9ed4cc22"
        );
        let group = |group: Value| hash(&json!({"hooks": {"PreToolUse": [group]}}).to_string());
        assert_eq!(
            group(json!({"hooks": [hook("'/my apps/argus' hook codex")]})),
            "sha256:cbf9c61f0f1607132157fdbdc57006b7c5184af8c19ff4f94084fbbc7bbddfca"
        );
        let mut says = hook("/x/argus hook codex");
        says["timeout"] = json!(0);
        says["statusMessage"] = json!("Argus \"é\"");
        assert_eq!(
            group(json!({"matcher": "Bash|Edit", "hooks": [says]})),
            "sha256:439f4f6f9054bb0e918953e78f4be772c2f831aed9eb08ecd3b6d9f913e248d6"
        );
        // Worked out from the source of 0.180.0: what is not set is not in it.
        for (failure, roots, expected) in [
            (
                "continue",
                false,
                "3fcd3a4755f7ca88512ebef1cb34ccce0dd2351688536f308e92eaf18547f972",
            ),
            (
                "block",
                true,
                "217ecf52eb8b9ab912d8becbe62810b0602397a86c76b8fc9c16da0f5ffaf114",
            ),
        ] {
            let mut says = hook("/x/argus hook codex");
            says["onFailure"] = json!(failure);
            says["includeWorkspaceRoots"] = json!(roots);
            assert_eq!(group(json!({"hooks": [says]})), format!("sha256:{expected}"));
        }
    }

    #[test]
    fn it_goes_in_and_out_and_every_other_byte_stays() {
        for text in [
            // As people and programs write them: over lines, in one, with tabs, with \r\n.
            "{\n  \"hooks\": {\n    \"PreToolUse\": [\n      {\n        \"matcher\": \"Bash\",\n        \"hooks\": [\n          { \"type\": \"command\", \"command\": \"check.sh\" }\n        ]\n      }\n    ]\n  }\n}\n",
            "{\"hooks\":{\"PreToolUse\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"check.sh\"}]}]}}",
            "{ \"hooks\" : { \"PreToolUse\" : [ { \"hooks\" : [ ] , \"matcher\" : \"x\" } ] } , \"description\" : \"m\\u0069ne\" }",
            "{\r\n\t\"description\": \"mine\",\r\n\t\"hooks\": {\r\n\t\t\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"say \\\"a, b\\\"\"}]}]\r\n\t}\r\n}\r\n",
            // Numbers in the spelling they have: Codex's hash of a hook has them.
            "{\"hooks\": {\"PreToolUse\": [{\"hooks\": [{\"type\": \"mcp_tool\", \"server\": \"s\", \"tool\": \"t\", \"input\": {\"a\": 1.50, \"b\": 1e2}}]}], \"Stop\": []}}",
            "{\"description\": \"mine\"}",
            "\n\n{\n\n  \"description\": \"mine\"\n}\n\n",
        ] {
            let with = on(text);
            assert_eq!(with_entry(&with, Path::new(PROGRAM)), Ok(None), "{with}");
            assert_eq!(parse(&with).unwrap()["description"], parse(text).unwrap()["description"]);
            assert_eq!(off(&with), text, "{with}");
        }
        // Between the others, on lines of its own like theirs.
        let with = on("{\n  \"hooks\": {\n    \"PreToolUse\": [\n      {\"matcher\": \"x\"}\n    ]\n  }\n}\n");
        assert!(
            with.contains(
                "      {\"matcher\": \"x\"},\n      {\n        \"matcher\": \"^Bash$\",\n        \"hooks\": ["
            ),
            "{with}"
        );
    }

    #[test]
    fn nothing_but_empty_parts_says_the_same() {
        for text in [
            "{}",
            " { } ",
            r#"{"hooks": {}}"#,
            r#"{"hooks": {"PreToolUse": []}}"#,
            r#"{"hooks": {"PreToolUse": [{"hooks": []}], "Stop": []}}"#,
        ] {
            let left = off(&on(text));
            assert!(same(text, &left), "{text} became {left}");
            assert!(same(text, "{}") && same("", text), "{text}");
        }
        assert!(!same(r#"{"description": "mine"}"#, "{}"));
        assert!(!same(
            r#"{"hooks": {"PreToolUse": [{"hooks": []}, {"matcher": "x"}]}}"#,
            "{}"
        ));
        assert!(!same("{", "{"));
    }

    #[test]
    fn no_other_hook_moves_when_it_goes() {
        // Added behind Argus's while that was in.
        let text = json!({"hooks": {"PreToolUse": [
            {"hooks": [hook("first.sh")]},
            group(LINE),
            {"matcher": "Bash", "hooks": [hook("guard.sh"), hook("log.sh")]},
        ]}})
        .to_string();
        let left = off(&text);
        assert_eq!(places(&left), ["0:0 first.sh", "2:0 guard.sh", "2:1 log.sh"]);
        // The next entry takes the place that was left, where Codex still trusts it.
        let again = on(&left);
        assert_eq!(places(&again)[1], format!("1:0 {LINE}"));
        assert_eq!(parse(&again).unwrap(), parse(&text).unwrap());
    }

    #[test]
    fn a_hook_in_argus_own_group_moves_and_that_is_said() {
        let behind = json!({"hooks": {"PreToolUse": [{"hooks": [hook(LINE), hook("guard.sh")]}]}});
        let (left, moved) = without_entry(&behind.to_string()).unwrap().unwrap();
        assert!(moved);
        assert_eq!(places(&left), ["0:0 guard.sh"]);
        let before = json!({"hooks": {"PreToolUse": [{"hooks": [hook("guard.sh"), hook(LINE)]}]}});
        assert_eq!(places(&off(&before.to_string())), ["0:0 guard.sh"]);
    }

    #[test]
    fn an_entry_that_is_there_keeps_its_place_and_its_form() {
        // Of an install somewhere else, in a group with a hook of the person's, and with
        // another timeout: only the program changes.
        let text = json!({"hooks": {"PreToolUse": [
            {"matcher": "Bash", "hooks": [
                {"type": "command", "command": "'/opt/old place/argus' hook codex", "timeout": 30},
                hook("guard.sh"),
            ]},
            {"hooks": [hook("log.sh")]},
        ]}})
        .to_string();
        let new = on(&text);
        assert_eq!(new, text.replace("'/opt/old place/argus' hook codex", LINE));
        assert_eq!(
            with_entry(&new, Path::new(PROGRAM)),
            Ok(None),
            "the timeout is the person's"
        );
        // Of several one is left, and what stands behind the others stays where it is.
        let several = json!({"hooks": {"PreToolUse": [
            {"hooks": [hook("/a/argus-0.4.0 hook codex")]},
            {"hooks": [hook("/b/argus hook codex")]},
            {"hooks": [hook("guard.sh")]},
            {"hooks": [hook("/c/argus hook codex")]},
        ]}});
        assert_eq!(
            places(&on(&several.to_string())),
            [format!("0:0 {LINE}"), "2:0 guard.sh".to_string()]
        );
    }

    #[test]
    fn hooks_are_told_apart_by_their_program() {
        for line in [
            "argus hook codex",
            "/a/argus hook codex",
            "'/a b/argus' hook codex 2>/dev/null || true",
            "/Users/dev/Downloads/argus-0.4.0 hook codex 2>/dev/null || true",
            "/Users/dev/artkit/.local/bin/argus hook codex",
        ] {
            assert!(is_ours(line) && !is_rtk(line), "{line}");
        }
        for line in [
            "rtk hook codex",
            "echo argus hook codex",
            "/a/argus hook claude",
            "/argus/run.sh hook codex",
        ] {
            assert!(!is_ours(line), "{line}");
        }
        assert!(is_rtk("/opt/homebrew/bin/rtk hook codex"));
    }

    #[test]
    fn a_file_in_another_form_is_not_touched() {
        for text in [
            "[]",
            "{",
            "null",
            r#"{"hooks": []}"#,
            r#"{"hooks": null}"#,
            r#"{"hooks": {"PreToolUse": {}}}"#,
            // Two lists: which one Codex would take is not clear.
            r#"{"hooks": {"PreToolUse": [{"hooks": [], "hooks": []}, "x"]}} x"#,
        ] {
            assert!(with_entry(text, Path::new(PROGRAM)).is_err(), "{text}");
        }
    }

    #[test]
    fn what_codex_refuses_is_named() {
        let with = |hook: &str| format!(r#"{{"hooks": {{"Stop": [{{"hooks": [{hook}]}}]}}}}"#);
        for (file, why) in [
            (r#"{"version": 1, "hooks": {}}"#.to_string(), "unknown field `version`"),
            (r#"{"hooks": {}, "hooks": {}}"#.to_string(), "duplicate field `hooks`"),
            (r#"{"hooks": {"Stop": {}}}"#.to_string(), "expected a sequence"),
            (
                r#"{"hooks": {"PreToolUse": [{"matcher": ["Bash"]}]}}"#.to_string(),
                "expected a string",
            ),
            (with(r#"{"type": "http", "url": "x"}"#), "unknown variant `http`"),
            (with(r#"{"command": "x"}"#), "missing field `type`"),
            (with(r#"{"type": "command"}"#), "missing field `command`"),
            (with(r#"{"type": "command", "command": ["x"]}"#), "expected a string"),
            (
                with(r#"{"type": "command", "command": "x", "timeout": 30.0}"#),
                "`30.0`",
            ),
            (with(r#"{"type": "command", "command": "x", "timeout": -1}"#), "`-1`"),
            (
                with(r#"{"type": "mcp_tool", "server": "a", "tool": "b", "input": {"c": [{"d": null}]}}"#),
                "representable as TOML",
            ),
            (
                with(r#"{"type": "mcp_tool", "server": "a", "tool": "b", "input": {"c": [18446744073709551615]}}"#),
                "representable as TOML",
            ),
            (r#"{"hooks": {"Interrupt": {}}}"#.to_string(), "expected a sequence"),
            (
                r#"{"hooks": {"PreModelRequest": {}}}"#.to_string(),
                "expected a sequence",
            ),
            (
                with(r#"{"type": "command", "command": "x", "onFailure": "stop"}"#),
                "unknown variant `stop`",
            ),
            (
                with(r#"{"type": "command", "command": "x", "includeWorkspaceRoots": "yes"}"#),
                "expected a boolean",
            ),
            (
                with(r#"{"type": "mcp_tool", "server": "a", "tool": "b", "additionalContextLimit": -1}"#),
                "`-1`",
            ),
            ("{\"hooks\": {},}".to_string(), "trailing comma"),
        ] {
            let said = refused(&file).unwrap_or_default();
            assert!(said.contains(why), "{file}: {said}");
        }
        for file in [
            String::new(),
            "{}".to_string(),
            r#"{"description": "mine"}"#.to_string(),
            with(r#"{"type": "command", "command": "x", "timeout": null, "note": 1}"#),
            with(
                r#"{"type": "mcp_tool", "server": "a", "tool": "b"}, {"type": "prompt", "prompt": "x"}, {"type": "agent"}"#,
            ),
            with(r#"{"type": "mcp_tool", "server": "a", "tool": "b", "input": {"c": [9223372036854775807]}}"#),
            with(r#"{"type": "command", "command": "x", "onFailure": "block", "includeWorkspaceRoots": true}"#),
            // Values in the order of the fields.
            r#"{"hooks": {"Stop": [[], ["x"]]}}"#.to_string(),
            with(r#"["command", "x.sh"]"#),
            // An event that Codex does not know.
            r#"{"hooks": {"MyEvent": [{"hooks": [{"type": "http"}]}], "PreToolUse": [{"hooks": []}]}}"#.to_string(),
            on(""),
        ] {
            assert_eq!(refused(&file), None, "{file}");
        }
    }

    #[test]
    fn trust_is_read_as_codex_keeps_it() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("hooks.json");
        let text = on(r#"{"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "a.sh"}]}]}}"#);
        let entry = entry(&parse(&text).unwrap()).unwrap();
        assert_eq!(entry.program, Path::new(PROGRAM));
        let stands = |path: &str, place: &str, rest: &str| {
            let config = format!("[hooks.state.\"{path}:pre_tool_use:{place}\"]\n{rest}\n");
            trust(
                config.parse::<toml_edit::DocumentMut>().unwrap().as_table(),
                &file,
                &entry,
            )
        };
        let path = file.to_string_lossy().to_string();
        let trusted = format!("trusted_hash = \"{}\"", entry.hash);
        assert_eq!(stands(&path, "1:0", &trusted), Trust::Given);
        assert_eq!(stands(&path, "0:0", &trusted), Trust::Missing);
        assert_eq!(stands("/another/hooks.json", "1:0", &trusted), Trust::Missing);
        assert_eq!(stands(&path, "1:0", "trusted_hash = \"sha256:0\""), Trust::ForAnother);
        assert_eq!(
            stands(&path, "1:0", &format!("{trusted}\nenabled = false")),
            Trust::SwitchedOff
        );
        assert_eq!(stands(&path, "1:0", "enabled = true"), Trust::Missing);
        assert_eq!(trust(&toml_edit::Table::new(), &file, &entry), Trust::Missing);
        // Codex follows the links in the path of its folder.
        #[cfg(unix)]
        {
            let link = home.path().join("link");
            std::os::unix::fs::symlink(home.path(), &link).unwrap();
            let linked = link.join("hooks.json").to_string_lossy().to_string();
            assert_eq!(stands(&linked, "1:0", &trusted), Trust::Given);
        }
    }
}
