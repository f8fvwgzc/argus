//! What a conversation made or changed in the files of its project: read from
//! its patches, and found again in those files as they are now. The map after a
//! compaction names it, so that nobody has to search for it or makes it a
//! second time, and so do the maps after the later compactions.

use super::behind::{has_word, telling, Edit};
use super::PATCH;
use argus_core::schema::{last_part, Place, Schema};
use argus_core::{kind, NodeLabel, NodeRec};
use argus_retrieve::names::local_name;
use argus_retrieve::near_tables::one_line;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// Lines of a symbol or a table its own name is looked for in: decorators and
/// attributes stand in front of it, or the name stands on a line of its own.
const DEFINED_WITHIN: usize = 12;
/// Lines of a table that is a constant, at most.
const TABLE_LINES: usize = 200;
/// Characters of a name with what is around it in the file, at most.
const NAME_CHARS: usize = 60;

/// A file the conversation changed, as the note behind a summary keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Changed {
    /// With its folder: the conversation may go on in another one.
    pub file: String,
    /// What it made or changed there, by its name inside the file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
}

/// What `items` handed to the patch tool, by call id. A patch in a command or
/// in a script is read from there.
pub(super) fn patches(items: &[Value]) -> HashMap<String, Edit> {
    let field = |item: &Value, key: &str| item.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    items
        .iter()
        .filter(|item| item.get("name").and_then(Value::as_str) == Some("apply_patch"))
        .map(|item| {
            let arguments = field(item, "arguments");
            let parsed: Option<serde_json::Map<String, Value>> = serde_json::from_str(&arguments).ok();
            let mut given = parsed.iter().flat_map(|args| args.values()).filter_map(Value::as_str);
            let patch = given.find(|text| text.contains(PATCH)).map(str::to_string);
            let text = patch.unwrap_or(arguments + &field(item, "input"));
            (field(item, "call_id"), Edit::new(&text, None))
        })
        .collect()
}

/// What `s` is called in a map: its name inside the file, and that of a heading
/// or a block alone.
pub(super) fn name_of(s: &NodeRec) -> &str {
    let name = local_name(s);
    let is_long = name.chars().count() > NAME_CHARS;
    if is_long || s.kind == kind::SECTION {
        return &s.name;
    }
    name
}

/// Of a file with the lines `text`, the `symbols` the conversation made or
/// changed: those that have a line one of its patches `added`. What it made
/// comes first, then what it changed, each by how much was written there, and
/// tests last. What is new is named without its parts, a change by the innermost
/// symbol around it.
pub(super) fn written<'a>(symbols: &'a [NodeRec], text: &str, added: &[HashSet<String>]) -> Vec<&'a NodeRec> {
    let lines: Vec<&str> = text.lines().collect();
    let added: HashSet<&str> = added.iter().flatten().map(String::as_str).collect();
    let mut times: HashMap<&str, usize> = HashMap::new();
    for line in lines.iter().filter_map(|line| telling(line)) {
        *times.entry(line).or_default() += 1;
    }
    // One that stands there twice may be the other one.
    let is_written = |line: &str| telling(line).is_some_and(|line| times[line] == 1 && added.contains(line));
    let is_made = |s: &NodeRec| {
        let name = s.name.rsplit(' ').next().unwrap_or(&s.name);
        let from = usize::try_from(s.start_line - 1).unwrap_or(0);
        let length = usize::try_from(s.end_line - s.start_line + 1).unwrap_or(0);
        let mut first = lines.iter().skip(from).take(length.min(DEFINED_WITHIN));
        first
            .find(|line| has_word(line, name))
            .is_some_and(|line| is_written(line))
    };
    // What lies inside a symbol stands behind it.
    let mut sorted: Vec<&NodeRec> = symbols.iter().collect();
    sorted.sort_by_key(|s| (s.start_line, Reverse(s.end_line)));
    let mut next = 0;
    // The symbols around a line, the innermost last, and by their ids what was
    // written in each: whether the symbol is new, and the lines.
    let mut around: Vec<&NodeRec> = Vec::new();
    let mut found: HashMap<&str, (&NodeRec, bool, usize)> = HashMap::new();
    let numbers = (1_i64..).zip(&lines).filter(|(_, line)| is_written(line));
    for (n, _) in numbers {
        while let Some(s) = sorted.get(next).filter(|s| s.start_line <= n) {
            next += 1;
            around.retain(|o| o.end_line >= s.start_line);
            if s.end_line < n {
                continue;
            }
            if is_made(s) {
                found.insert(&s.id, (s, true, 0));
            }
            around.push(s);
        }
        around.retain(|o| o.end_line >= n);
        if let Some(s) = around.last() {
            found.entry(&s.id).or_insert((s, false, 0)).2 += 1;
        }
    }
    // The name says what a symbol is a part of, wherever it stands: Rust and Go
    // write the methods beside the type.
    let made: HashSet<&str> = found
        .values()
        .filter(|f| f.1)
        .map(|f| f.0.qualified_name.as_str())
        .collect();
    let whole = |s: &'a NodeRec| {
        let name = s.qualified_name.as_str();
        let mut around = name.match_indices('.').map(|(at, _)| &name[..at]);
        around.find(|outer| made.contains(outer)).unwrap_or(name)
    };
    let mut lines: HashMap<&str, usize> = HashMap::new();
    for (s, _, written) in found.values() {
        *lines.entry(whole(s)).or_default() += written;
    }
    let mut named: Vec<(&NodeRec, bool)> = found.values().map(|(s, made, _)| (*s, *made)).collect();
    named.retain(|(s, _)| whole(s) == s.qualified_name);
    named.sort_by_key(|(s, made)| {
        let name = s.qualified_name.as_str();
        (s.is_test, !made, Reverse(lines[name]), s.start_line, name)
    });
    named.into_iter().map(|(s, _)| s).collect()
}

/// The last line of the statement that starts at line `from`, by its brackets;
/// `from` when they say nothing.
fn end_of_statement(lines: &[&str], from: i64) -> i64 {
    let mut open = 0;
    for (n, line) in (1_i64..).zip(lines).skip_while(|(n, _)| *n < from).take(TABLE_LINES) {
        open += line.matches(['(', '[', '{']).count() as i64;
        open -= line.matches([')', ']', '}']).count() as i64;
        if open <= 0 {
            return n;
        }
    }
    from
}

/// The tables that `file`, with the lines `text`, defines: by the id of the
/// class, the constant, the block or the function that has them, the names its own
/// does not say, in the order they stand there; and, as symbols, those that stand
/// in none (a constant that no other file can import). Only what stands at its
/// place in the file is one.
pub(super) fn tables_of(
    schema: &Schema,
    file: &str,
    text: &str,
    symbols: &[NodeRec],
) -> (HashMap<String, Vec<String>>, Vec<NodeRec>) {
    let lines: Vec<&str> = text.lines().collect();
    let tables = schema.databases.iter().flat_map(|d| &d.tables).filter(|t| t.certain);
    let mut places: Vec<(&Place, &str)> = tables
        .flat_map(|t| {
            [&t.place]
                .into_iter()
                .chain(&t.models)
                .map(|place| (place, last_part(&t.name)))
        })
        .filter(|(place, _)| place.file == file)
        .collect();
    places.sort_by_key(|(place, _)| place.line);
    let mut names: HashMap<String, Vec<String>> = HashMap::new();
    let mut others: Vec<NodeRec> = Vec::new();
    for (place, name) in places {
        let from = usize::try_from(place.line - 1).unwrap_or(lines.len());
        let mut first = lines.iter().skip(from).take(DEFINED_WITHIN);
        if !first.any(|line| has_word(line, name) || has_word(line, &place.what)) {
            continue;
        }
        let name = one_line(name);
        let around = |s: &&NodeRec| s.start_line <= place.line && place.line <= s.end_line;
        // The innermost starts last.
        match symbols.iter().filter(around).max_by_key(|s| s.start_line) {
            Some(s) => {
                let names = names.entry(s.id.clone()).or_default();
                // A class that creates its table is one of its models too.
                if !has_word(&s.name, &name) && !names.contains(&name) {
                    names.push(name);
                }
            }
            None if others.iter().any(|o| o.start_line == place.line) => {}
            None => {
                let shown = format!("table {name}");
                others.push(NodeRec {
                    file_path: file.to_string(),
                    start_line: place.line,
                    end_line: end_of_statement(&lines, place.line),
                    ..NodeRec::bare(&shown, NodeLabel::DbTable, &shown, &shown, "")
                });
            }
        }
    }
    (names, others)
}
