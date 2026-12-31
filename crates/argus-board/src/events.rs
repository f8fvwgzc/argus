//! What a CLI says while it works, one JSON object per line: what the lines
//! of both mean for a run. `codex` and `claude` read their own.

use argus_providers::{Heard, Tokens};
use serde_json::Value;
use std::io::{BufRead, ErrorKind};
use std::path::Path;

/// Longest line kept. The output of a command comes as one line and has no
/// limit of its own; a longer line is read past, not stored.
const LINE_MAX: usize = 4 * 1024 * 1024;

/// What a line means for a run.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    /// The tool servers it started with, said by Claude Code only.
    Servers(Vec<String>),
    /// The thread the run is in.
    Thread(String),
    /// The model has the prompt and works on it.
    Turn,
    /// Something it said, or a step it took.
    Heard(Heard),
    /// What the tool call `id` gave, said apart from the call.
    Output {
        id: String,
        text: String,
        ok: bool,
    },
    Used(Tokens),
    /// The turn ended well.
    Done,
    /// The turn ended with this error.
    Failed(String),
    /// An error on the way; the CLI may try again.
    Error(String),
    /// Something the developer should know that is no reason for a failure.
    Warned(String),
    /// The model's own list of steps: which of them it has marked as done, in their order.
    Todo(Vec<bool>),
}

/// An id that can go back on the command line.
pub(crate) fn is_thread_id(id: &str) -> bool {
    !id.starts_with('-')
        && (1..=64).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// The sentence in an error: the provider's errors arrive as JSON in the text.
pub(crate) fn error_text(text: &str) -> String {
    let text = text.trim();
    let inner = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from));
    match inner.as_deref().unwrap_or(text) {
        "" => "The model reported an error without a message".to_string(),
        text => text.to_string(),
    }
}

/// A path as it is shown: inside the folder of the run.
pub(crate) fn shown_path(path: &str, dir: &Path) -> String {
    let path = Path::new(path);
    path.strip_prefix(dir).unwrap_or(path).to_string_lossy().into_owned()
}

/// The arguments of a tool call in a few words: its plain values, in order.
pub(crate) fn plain_values(args: &Value) -> String {
    let values = args.as_object().into_iter().flat_map(|args| args.values());
    let plain = values.filter_map(|value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    });
    plain.collect::<Vec<_>>().join(" ")
}

/// A tool for files at another computer under the name the same step has in other
/// conversations, and what it is about: the repository and the file. What is written into a
/// file is never a part of the row.
pub(crate) fn step_there(tool: &str, args: &Value) -> (String, String) {
    let name = match tool {
        "write_file" | "edit_file" | "delete_file" | "move_file" => "edit",
        "search_text" => "search_code",
        tool => tool,
    };
    let text = |key: &str| args[key].as_str().filter(|text| !text.is_empty());
    let keys: &[&str] = match tool {
        "search_text" => &["repo", "text", "folder"],
        "move_file" => &["repo", "from", "to"],
        "list_files" => &["repo", "folder", "match"],
        _ => &["repo", "path"],
    };
    let words: Vec<&str> = keys.iter().filter_map(|key| text(key)).collect();
    (name.to_string(), words.join(" "))
}

/// The texts in the content of a message or a tool's result.
pub(crate) fn text_of(content: &Value) -> String {
    let parts = content.as_array().into_iter().flatten();
    let texts: Vec<&str> = match content.as_str() {
        Some(text) => vec![text],
        None => parts.filter_map(|part| part["text"].as_str()).collect(),
    };
    texts.join("\n")
}

/// Call `each` with every line of `from` until it ends. Lines above
/// [`LINE_MAX`] are skipped, so memory stays bounded.
pub(crate) fn each_line(mut from: impl BufRead, mut each: impl FnMut(&[u8])) {
    let mut line: Vec<u8> = Vec::new();
    let mut skipping = false;
    loop {
        let chunk = match from.fill_buf() {
            Ok([]) => break,
            Ok(chunk) => chunk,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let end = chunk.iter().position(|b| *b == b'\n');
        let used = end.map_or(chunk.len(), |i| i + 1);
        if line.len() + used > LINE_MAX {
            skipping = true;
            line = Vec::new();
        }
        if !skipping {
            line.extend_from_slice(&chunk[..used]);
        }
        from.consume(used);
        if end.is_some() {
            if !skipping {
                each(&line);
            }
            line.clear();
            skipping = false;
        }
    }
    if !line.is_empty() {
        each(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn helpers_say_it_in_a_few_words() {
        assert!(is_thread_id("0199a213-81c0-7800-8aa1-bbab2a035a53"));
        assert!(["--last", "a b", ""].iter().all(|id| !is_thread_id(id)));
        let nested = json!({ "type": "error", "status": 400, "error": { "message": "bad model" } });
        assert_eq!(error_text(&nested.to_string()), "bad model");
        assert_eq!(error_text(" no credit\n"), "no credit");
        assert!(error_text("").contains("without a message"));
        assert_eq!(shown_path("/w/src/a.rs", Path::new("/w")), "src/a.rs");
        assert_eq!(shown_path("/etc/hosts", Path::new("/w")), "/etc/hosts");
        let args = json!({ "query": "total due", "limit": 5, "deep": true, "in": ["a"] });
        assert_eq!(plain_values(&args), "total due 5");
        let parts = json!([{ "type": "text", "text": "a" }, { "type": "image" }, { "type": "text", "text": "b" }]);
        assert_eq!((text_of(&parts), text_of(&json!("c"))), ("a\nb".into(), "c".into()));
        assert_eq!(text_of(&Value::Null), "");
    }

    #[test]
    fn a_huge_line_is_read_past() {
        let mut input = b"first\n".to_vec();
        input.resize(input.len() + LINE_MAX + 10, b'x');
        input.extend_from_slice(b"\nlast");
        let mut seen: Vec<String> = Vec::new();
        each_line(std::io::BufReader::new(&input[..]), |l| {
            seen.push(String::from_utf8_lossy(l).trim().to_string());
        });
        assert_eq!(seen, ["first", "last"]);
    }
}
