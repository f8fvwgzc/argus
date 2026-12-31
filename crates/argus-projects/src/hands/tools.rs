//! The tools as the agent's program is told of them, and what it sends when it calls one.

use super::look::{HITS, HITS_MOST, LINES, LINES_MOST, LISTED, LISTED_MOST};
use serde_json::{json, Map, Value};

/// The name, whether it changes something, the description, the arguments and those that must
/// be there.
type Tool = (&'static str, bool, String, Value, &'static [&'static str]);

/// What `show_changes` does in a turn that only reads.
const CHANGES_READ: &str = "Show what the whole branch changes. With `path` all lines of one file.";

/// Descriptions are short: they are sent with every conversation.
fn all() -> [Tool; 8] {
    let text = |about: &str| json!({ "type": "string", "description": about });
    let number =
        |about: String, most: usize| json!({ "type": "integer", "minimum": 1, "maximum": most, "description": about });
    let flag = |about: &str| json!({ "type": "boolean", "description": about });
    let path = || text("Path from the top folder of the repository, for example src/app.ts");
    let like = || text("Only files like this: *.ts, src/**/*.{ts,tsx}, or a part of the path");
    let folder = || text("Only below this folder, for example src");
    [
        (
            "list_files",
            false,
            "List the files of the repository. When there are too many: its folders, with how many files are in each.".into(),
            json!({
                "folder": folder(),
                "match": like(),
                "limit": number(format!("Most files to list, {LISTED} when left out"), LISTED_MOST),
            }),
            &[],
        ),
        (
            "read_file",
            false,
            format!("Read a text file, with line numbers. Gives {LINES} lines; go on with `from`."),
            json!({
                "path": path(),
                "from": json!({ "type": "integer", "minimum": 1, "description": "First line, 1 when left out" }),
                "lines": number(format!("How many lines, {LINES} when left out"), LINES_MOST),
            }),
            &["path"],
        ),
        (
            "search_text",
            false,
            "Find the lines that have a text, in all files or below a folder. Files that hold keys are left out.".into(),
            json!({
                "text": text("The text as it is in one line, or a pattern with `regex`"),
                "regex": flag("`text` is a regular expression"),
                "ignore_case": flag("Capitals make no difference"),
                "folder": folder(),
                "match": like(),
                "limit": number(format!("Most lines to give, {HITS} when left out"), HITS_MOST),
            }),
            &["text"],
        ),
        (
            "show_changes",
            false,
            "Show what is changed: by the whole branch, or by you in this turn. With `path` all lines of one file.".into(),
            json!({
                "of": { "type": "string", "enum": ["branch", "mine"], "description": "`mine`: only what you changed now" },
                "path": path(),
            }),
            &[],
        ),
        (
            "write_file",
            true,
            "Make a new file, or replace a whole one that you have read to its end. For a part of a file use edit_file.".into(),
            json!({ "path": path(), "text": text("All of the new text") }),
            &["path", "text"],
        ),
        (
            "edit_file",
            true,
            "Replace a text in a file. `old` must be there exactly once, blanks included, without line numbers.".into(),
            json!({
                "path": path(),
                "old": text("The text to replace, exactly as it is in the file"),
                "new": text("What stands there afterwards"),
                "all": flag("Replace it in every place"),
            }),
            &["path", "old", "new"],
        ),
        ("delete_file", true, "Delete a file.".into(), json!({ "path": path() }), &["path"]),
        (
            "move_file",
            true,
            "Move a file or give it another name. Missing folders are made.".into(),
            json!({ "from": path(), "to": text("The new path. Nothing may be there yet") }),
            &["from", "to"],
        ),
    ]
}

/// The tools as MCP's `tools/list` gives them: `name`, `description`, `inputSchema` and
/// `annotations`. Those that change something are there only for a turn that may `write`.
/// `repos`: the names of its repositories; with one of them `repo` can be left out.
pub fn tools(write: bool, repos: &[String]) -> Vec<Value> {
    let offered = all().into_iter().filter(|(_, changes, ..)| write || !changes);
    let listed = offered.map(|(name, changes, description, arguments, needed)| {
        let mut properties = Map::new();
        let mut needed = needed.to_vec();
        if repos.len() > 1 {
            properties.insert(
                "repo".into(),
                json!({ "type": "string", "enum": repos, "description": "Which repository" }),
            );
            needed.insert(0, "repo");
        }
        properties.extend(arguments.as_object().cloned().unwrap_or_default());
        let mut description = description;
        if name == "show_changes" && !write {
            // Nothing is the agent's own in a turn that only reads.
            properties.remove("of");
            description = CHANGES_READ.to_string();
        }
        let annotations = match changes {
            true => json!({ "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false }),
            false => json!({ "readOnlyHint": true, "openWorldHint": false }),
        };
        json!({
            "name": name,
            "description": description,
            "inputSchema": { "type": "object", "properties": properties, "required": needed },
            "annotations": annotations,
        })
    });
    listed.collect()
}

/// What came with a call.
pub(super) struct Args<'a> {
    given: Option<&'a Map<String, Value>>,
}

impl<'a> Args<'a> {
    /// An error unless `tool` is one that this turn has, with arguments that it knows. A name
    /// that is not known is told, not passed over: the agent would go on with half of what it
    /// asked for.
    pub(super) fn of(tool: &str, given: &'a Value, write: bool) -> Result<Args<'a>, String> {
        let tools = all();
        let names = |tools: &[Tool]| {
            let names = tools.iter().filter(|(_, changes, ..)| write || !changes);
            names.map(|(name, ..)| *name).collect::<Vec<_>>().join(", ")
        };
        let Some((name, changes, _, arguments, needed)) = tools.iter().find(|(name, ..)| *name == tool) else {
            return Err(format!("There is no such tool here. There are: {}.", names(&tools)));
        };
        if *changes && !write {
            return Err(format!(
                "This turn only reads, so {name} cannot be used. Say in your answer what should be changed."
            ));
        }
        let given = match given {
            Value::Null => None,
            Value::Object(given) => Some(given),
            _ => return Err(format!("Call {name} with its arguments as an object.")),
        };
        let known = arguments.as_object().into_iter().flat_map(|all| all.keys());
        let known: Vec<&str> = known.map(String::as_str).collect();
        let list = |names: &[&str]| {
            names
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let is_known = |one: &&String| *one == "repo" || known.contains(&one.as_str());
        if let Some(other) = given.into_iter().flat_map(Map::keys).find(|one| !is_known(one)) {
            return Err(format!(
                "{name} has no argument `{}`. It takes {}.",
                super::paths::shown(other),
                list(&known)
            ));
        }
        let is_there = |one: &&&str| {
            given
                .and_then(|all| all.get(**one))
                .is_some_and(|value| !value.is_null())
        };
        let missing: Vec<&str> = needed.iter().filter(|one| !is_there(one)).copied().collect();
        if !missing.is_empty() {
            return Err(format!("{name} needs {}.", list(&missing)));
        }
        Ok(Args { given })
    }

    fn get(&self, name: &str) -> Option<&'a Value> {
        self.given?.get(name).filter(|value| !value.is_null())
    }

    pub(super) fn text(&self, name: &str) -> Result<Option<&'a str>, String> {
        let no = || format!("`{name}` must be a text.");
        self.get(name).map(|value| value.as_str().ok_or_else(no)).transpose()
    }

    /// One that must be there, which [`Args::of`] has looked for.
    pub(super) fn must(&self, name: &str) -> Result<&'a str, String> {
        self.text(name)?.ok_or_else(|| format!("`{name}` is missing."))
    }

    /// From 1 to `most`. A larger one counts as `most`, and one in quotes as a number.
    pub(super) fn number(&self, name: &str, usual: usize, most: usize) -> Result<usize, String> {
        let Some(value) = self.get(name) else {
            return Ok(usual);
        };
        let number = match value {
            Value::String(text) => text.trim().parse().ok(),
            value => value.as_u64().or_else(|| {
                value
                    .as_f64()
                    .filter(|n| n.fract() == 0.0 && *n >= 0.0)
                    .map(|n| n as u64)
            }),
        };
        match number {
            Some(number) if number > 0 => Ok(usize::try_from(number).unwrap_or(most).min(most)),
            _ => Err(format!("`{name}` must be a whole number from 1 on.")),
        }
    }

    pub(super) fn flag(&self, name: &str) -> Result<bool, String> {
        match self.get(name) {
            None => Ok(false),
            Some(Value::Bool(is)) => Ok(*is),
            Some(Value::String(text)) if text == "true" => Ok(true),
            Some(Value::String(text)) if text == "false" => Ok(false),
            Some(_) => Err(format!("`{name}` must be true or false.")),
        }
    }
}
