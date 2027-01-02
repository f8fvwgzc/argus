//! What a small model writes where it should call a tool: the call as text, or that it is only
//! a language model.

use crate::ask::Tool;
use serde_json::Value;

/// So many bytes of an answer are looked at before its first word is passed on.
const OPENING: usize = 240;
/// How an answer can begin that says it cannot. Any other goes to the reader with its first word:
/// a small model can need ten seconds for the whole [`OPENING`].
const DOUBTFUL: [&str; 13] = [
    "i ",
    "i'",
    "as a",
    "sorry",
    "apolog",
    "unfortunately",
    "my ",
    "hello",
    "hi",
    "thank",
    "while ",
    "no",
    "to be ",
];
/// How an answer begins whose model forgot that it has tools.
const FORGOT: [&str; 9] = [
    "as a language model",
    "as a large language model",
    "as an ai",
    "as a text-based ai",
    "i am just a language model",
    "i'm just a language model",
    "i don't have the capability to directly",
    "i don't have direct access to your",
    "i cannot directly access your",
];
/// How it says no.
const NOT: [&str; 9] = [
    "cannot", "can't", "can not", "don't", "do not", "unable", "not able", "just a", "only",
];
/// What runs a command, for Codex and for Argus's own agent.
const RUNS: [&str; 4] = ["exec_command", "run_command", "shell_command", "shell"];
const MARKS: [(&str, &str); 2] = [("<tool_call>", "</tool_call>"), ("<tools>", "</tools>")];
const FENCE: &str = "```";

/// What a model says that it cannot, though it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cannot {
    /// Look into the folder, run a command.
    Look,
    /// Write code.
    Code,
}

/// What a model is told that has `tools` and said that it can do nothing.
pub(crate) fn told(cannot: Cannot, tools: &[Tool]) -> String {
    match cannot {
        Cannot::Look => look(tools),
        Cannot::Code => "You are a coding agent, and you can write code of every kind. Do now what the user's last \
                         message asks. Code goes into your answer, or into a file where you have a tool that changes \
                         files."
            .to_string(),
    }
}

fn look(tools: &[Tool]) -> String {
    let has = |name: &str| tools.iter().any(|tool| tool.called == name);
    let how = match RUNS.into_iter().find(|name| has(name)) {
        Some(runs) => format!(
            "Call `{runs}` now to look (for a question about git: `git status -sb`, `git log --oneline -5`), then"
        ),
        None => "Call the one that fits best now, then".to_string(),
    };
    format!(
        "You are not only a chat. You work in the user's folder, and the tools of this request are yours: what you \
         call is run there, and you read what it gives. {how} do what the user's last message asks, from what you \
         read."
    )
}

/// The beginning of `text`, as it is compared.
fn opening(text: &str) -> String {
    let begins: String = text.trim_start().chars().take(OPENING).collect();
    begins.to_lowercase().replace('\u{2019}', "'")
}

/// What `text`, the beginning of an answer, says that the model cannot do.
pub(crate) fn forgot(text: &str) -> Option<Cannot> {
    let begins = opening(text);
    if refuses_code(&begins) {
        return Some(Cannot::Code);
    }
    // "As an AI I can write code" is an answer.
    let says_no = NOT.iter().any(|words| begins.contains(words));
    (says_no && FORGOT.iter().any(|words| begins.contains(words))).then_some(Cannot::Look)
}

/// "I cannot generate or write code." That it cannot change a file may be true.
fn refuses_code(begins: &str) -> bool {
    let of_itself = |before: &str| {
        let before = before.trim_end();
        ["i", "i am", "i'm"].iter().any(|who| {
            let rest = before.strip_suffix(who);
            rest.is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric()))
        })
    };
    let no = [
        "cannot",
        "can't",
        "can not",
        "unable to",
        "not able to",
        "don't have the ability to",
        "do not have the ability to",
    ];
    no.iter().any(|no| {
        begins.match_indices(no).any(|(at, _)| {
            let rest = &begins[at + no.len()..];
            let rest = rest.split(['.', '!', '?', ';', '\n', ',']).next().unwrap_or_default();
            let has = |words: &[&str]| rest.split_whitespace().take(8).any(|word| words.contains(&word));
            of_itself(&begins[..at])
                && has(&["write", "generate", "create", "produce"])
                && has(&["code"])
                && !has(&["file", "files"])
        })
    })
}

/// Whether more of the beginning is needed to tell.
pub(crate) fn too_short(text: &str) -> bool {
    let begins = opening(text);
    let doubtful = |words: &str| begins.starts_with(words) || words.starts_with(begins.as_str());
    text.trim_start().len() < OPENING && DOUBTFUL.iter().any(|words| doubtful(words))
}

/// Where in `text` a call may begin: a line with one of the marks, with a fence that JSON follows,
/// or with JSON. `starts`: `text` is at the beginning of a line.
pub(crate) fn may_call(text: &str, starts: bool) -> Option<usize> {
    let mut at = 0;
    for (place, line) in text.split_inclusive('\n').enumerate() {
        let rest = text[at..].trim_start();
        let begins = |mark: &str| rest.starts_with(mark) || mark.starts_with(rest);
        let fenced = || {
            let Some(inside) = rest.strip_prefix(FENCE) else {
                return FENCE.starts_with(rest);
            };
            // The word behind a fence, then what stands in it.
            inside.split_once('\n').is_none_or(|(_, inside)| {
                let inside = inside.trim_start();
                inside.is_empty() || inside.starts_with('{') || MARKS.iter().any(|(mark, _)| inside.starts_with(mark))
            })
        };
        if (place > 0 || starts) && (rest.starts_with('{') || MARKS.iter().any(|(mark, _)| begins(mark)) || fenced()) {
            return Some(at);
        }
        at += line.len();
    }
    None
}

/// The calls that `text` ends with, each with the name and the arguments, and where they begin.
/// Only tools that were offered count, and nothing may stand behind the last one: an answer that
/// shows such a text and goes on is an answer.
pub(crate) fn calls(text: &str, starts: bool, tools: &[Tool]) -> Option<(usize, Vec<(String, String)>)> {
    let begins = may_call(text, starts)?;
    let (mut rest, mut found) = (&text[begins..], Vec::new());
    while !rest.trim().is_empty() {
        rest = rest.trim_start();
        let fence = rest.strip_prefix(FENCE).and_then(|inside| inside.split_once('\n'));
        rest = fence.map_or(rest, |(_, inside)| inside.trim_start());
        let mark = MARKS.iter().find(|(mark, _)| rest.starts_with(mark));
        rest = mark.map_or(rest, |(mark, _)| &rest[mark.len()..]);
        // What the marks hold can be several calls behind each other.
        loop {
            let mut json = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
            let call = named(json.next()?.ok()?, tools)?;
            found.push(call);
            rest = rest[json.byte_offset()..].trim_start();
            if !rest.starts_with('{') {
                break;
            }
        }
        // A model forgets the last mark at times.
        if let Some((_, end)) = mark {
            rest = rest.strip_prefix(end).unwrap_or(rest).trim_start();
        }
        if fence.is_some() {
            rest = rest.strip_prefix(FENCE).unwrap_or(rest);
        }
    }
    (!found.is_empty()).then_some((begins, found))
}

fn named(call: Value, tools: &[Tool]) -> Option<(String, String)> {
    let name = call["name"].as_str()?;
    let same = |tool: &&Tool| tool.called == name;
    let tool = tools.iter().find(same).or_else(|| {
        // A tool of a group by its own name, when only one has it.
        let mut own = tools.iter().filter(|tool| tool.name == name);
        own.next().filter(|_| own.next().is_none())
    })?;
    let arguments = call.get("arguments").or_else(|| call.get("parameters"))?;
    let arguments = match arguments {
        Value::String(text) => serde_json::from_str::<Value>(text)
            .is_ok_and(|own| own.is_object())
            .then(|| text.clone())?,
        Value::Object(_) => arguments.to_string(),
        _ => return None,
    };
    Some((tool.called.clone(), arguments))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_model_says_it_cannot_is_told_from_an_answer() {
        for code in [
            "I am sorry but i cannot generate or write code. my primary function is to analyze",
            "I'm sorry, but I can\u{2019}t write code for you.",
            "Sorry, I am unable to create any code here.",
            "As an AI, I do not have the ability to write code.",
        ] {
            assert_eq!(forgot(code), Some(Cannot::Code), "{code}");
        }
        let look = "As a language model AI, I don't have the capability to directly interact with Git";
        assert_eq!(forgot(look), Some(Cannot::Look));
        for answer in [
            "Yes, I can write code. What should it do?",
            "As an AI coding assistant I can write code for you. What should it do?",
            "I cannot change files in this chat. Here is the code for src/a.rs:",
            "I cannot write code into files here, but this is it:",
            "You cannot write code before the import.",
            "I have the ability to write code of every kind.",
            "I can't find a test that covers it. The code is in a.rs.",
        ] {
            assert_eq!(forgot(answer), None, "{answer}");
        }
    }

    #[test]
    fn only_an_answer_that_may_say_no_waits_for_more() {
        for doubtful in ["", "I", " I am", "As an", "Sor", "Unfortunately, the", "Hello! I", "\n"] {
            assert!(too_short(doubtful), "{doubtful}");
        }
        for answer in ["Yes", "The cache", "It warms", "Here is", "```rust\n", "In a.rs"] {
            assert!(!too_short(answer), "{answer}");
        }
        assert!(!too_short(&"I see. ".repeat(40)));
    }

    fn tools() -> Vec<Tool> {
        let tool = |called: &str, name: &str| Tool {
            called: called.into(),
            group: None,
            name: name.into(),
            plain: false,
        };
        vec![
            tool("exec_command", "exec_command"),
            tool("mcp__local_graph__search", "search"),
        ]
    }

    fn found(text: &str) -> Option<(usize, Vec<(String, String)>)> {
        calls(text, true, &tools())
    }

    #[test]
    fn a_call_that_was_written_as_text_is_one() {
        let json = r#"{"name": "exec_command", "arguments": {"cmd": "git branch"}}"#;
        let call = ("exec_command".to_string(), r#"{"cmd":"git branch"}"#.to_string());
        for text in [
            json.to_string(),
            format!("<tool_call>\n{json}\n</tool_call>"),
            format!("<tools>{json}</tools>\n"),
            format!("<tool_call>\n{json}"),
            format!("```json\n{json}\n```"),
            format!("```\n{json}\n```\n"),
            format!("```xml\n<tools>\n{json}\n</tools>\n```"),
        ] {
            assert_eq!(found(&text), Some((0, vec![call.clone()])), "{text}");
            let behind = format!("I look at the branches.\n\n{text}");
            assert_eq!(found(&behind), Some((24, vec![call.clone()])), "{behind}");
        }
        let two = format!("<tool_call>\n{json}\n</tool_call>\n<tool_call>\n{json}\n</tool_call>");
        assert_eq!(found(&two).unwrap().1.len(), 2);
        assert_eq!(found(&format!("{json}\n{json}")).unwrap().1.len(), 2);
        let other = r#"{"name": "search", "parameters": {"q": "x"}}"#;
        assert_eq!(found(other).unwrap().1[0].0, "mcp__local_graph__search");
        let text = r#"{"name": "exec_command", "arguments": "{\"cmd\": \"ls\"}"}"#;
        assert_eq!(found(text).unwrap().1[0].1, r#"{"cmd": "ls"}"#);
    }

    #[test]
    fn an_answer_that_shows_json_stays_an_answer() {
        let json = r#"{"name": "exec_command", "arguments": {"cmd": "ls"}}"#;
        for text in [
            format!("```json\n{json}\n```\nThis is how a call looks."),
            format!("A call looks like {json}"),
            r#"{"name": "shop", "version": "1.0.0"}"#.to_string(),
            r#"{"name": "remove_all", "arguments": {}}"#.to_string(),
            r#"{"name": "exec_command", "arguments": {"cmd": "ls""#.to_string(),
            r#"{"name": "exec_command", "arguments": 3}"#.to_string(),
            "```rust\nfn main() {}\n```".to_string(),
            "<tools>none</tools>".to_string(),
            String::new(),
        ] {
            assert_eq!(found(&text), None, "{text}");
        }
    }

    #[test]
    fn a_text_is_held_back_only_where_a_call_may_begin() {
        assert_eq!(may_call("Hello there", true), None);
        assert_eq!(may_call("Hello\n<tool", true), Some(6));
        assert_eq!(may_call("Hello\n``", true), Some(6));
        assert_eq!(may_call("Hello\n```json", true), Some(6));
        assert_eq!(may_call("Hello\n```rust\nfn", true), None);
        assert_eq!(may_call("Hello\n```json\n{", true), Some(6));
        assert_eq!(may_call("{", false), None);
        assert_eq!(may_call("{", true), Some(0));
        assert_eq!(may_call("a {\n b", true), None);
    }

    #[test]
    fn a_model_that_forgot_its_tools_is_known_by_its_first_words() {
        for text in [
            "I apologize for any confusion. As a language model AI, I don't have the capability to directly interact \
             with version control systems.",
            "I\u{2019}m sorry, but as an AI language model I can't run commands.",
            "I don't have direct access to your repository.",
        ] {
            assert!(forgot(text).is_some(), "{text}");
        }
        for text in ["The branch is `main`.", "As a last step I ran the tests.", ""] {
            assert!(forgot(text).is_none(), "{text}");
        }
        assert!(forgot(&format!("{} as an ai I cannot", "word ".repeat(80))).is_none());
    }
}
