//! A conversation as items of the Responses API.

use crate::input::{Exchange, Head, Output, ToolCall};
use crate::text::one_line;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// A tool output shorter than this is not worth cutting.
const SHORT: usize = 400;
const CUT: &str = "[Argus] This output was cut to make room. Call the tool again if you need it.";

/// The body of a request. The order of the fields is the order of the bytes.
#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    stream: bool,
    store: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<Value>,
    /// Without `store` the model's reasoning only survives when it is sent back.
    #[serde(skip_serializing_if = "Option::is_none")]
    include: Option<[&'static str; 1]>,
    prompt_cache_key: &'a str,
    instructions: &'a str,
    tools: &'a [Value],
    tool_choice: &'static str,
    parallel_tool_calls: bool,
    input: Vec<&'a Value>,
}

/// A model that reasons without being asked to gives its reasoning without the
/// encrypted content, and nothing is stored at the provider that its id could
/// name: sent back, it would be refused.
fn can_go_back(item: &Value) -> bool {
    !is(item, "reasoning") || item["encrypted_content"].is_string()
}

pub(crate) fn body(head: &Head, input: &[Value]) -> serde_json::Result<String> {
    let reasons = !head.effort.is_empty();
    let reasoning = if head.summary {
        json!({ "effort": head.effort, "summary": "auto" })
    } else {
        json!({ "effort": head.effort })
    };
    serde_json::to_string(&Request {
        model: &head.model,
        stream: true,
        store: false,
        reasoning: reasons.then_some(reasoning),
        include: reasons.then_some(["reasoning.encrypted_content"]),
        prompt_cache_key: &head.cache_key,
        instructions: &head.instructions,
        tools: &head.tools,
        tool_choice: "auto",
        parallel_tool_calls: true,
        input: input.iter().filter(|item| can_go_back(item)).collect(),
    })
}

pub(crate) fn user_message(text: &str) -> Value {
    json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] })
}

pub(crate) fn output(output: &Output) -> Value {
    json!({ "type": "function_call_output", "call_id": output.id, "output": output.text })
}

fn is(item: &Value, kind: &str) -> bool {
    item.get("type").and_then(Value::as_str) == Some(kind)
}

fn field<'a>(item: &'a Value, name: &str) -> &'a str {
    item.get(name).and_then(Value::as_str).unwrap_or("")
}

/// The calls among the items of an answer, in order.
pub(super) fn calls<'a>(items: impl IntoIterator<Item = &'a Value>) -> Vec<ToolCall> {
    items
        .into_iter()
        .filter(|item| is(item, "function_call"))
        .map(|item| {
            let args = match field(item, "arguments").trim() {
                "" => Ok(json!({})),
                text => serde_json::from_str::<Value>(text).map_err(|e| format!("the arguments are not JSON: {e}")),
            };
            ToolCall {
                id: field(item, "call_id").to_string(),
                name: one_line(field(item, "name"), 60),
                args: args.and_then(|v| match v {
                    Value::Object(_) => Ok(v),
                    _ => Err("the arguments must be a JSON object".to_string()),
                }),
            }
        })
        .collect()
}

/// The ids of the calls without an output.
pub(crate) fn open_calls(input: &[Value]) -> Vec<String> {
    let ids = |kind| {
        input
            .iter()
            .filter(move |item| is(item, kind))
            .map(|i| field(i, "call_id"))
    };
    let answered: HashSet<&str> = ids("function_call_output").collect();
    ids("function_call")
        .filter(|id| !answered.contains(id))
        .map(str::to_string)
        .collect()
}

/// The calls with an output, in the order of these.
pub(crate) fn exchanges(input: &[Value]) -> Vec<Exchange> {
    let calls: HashMap<String, ToolCall> = calls(input).into_iter().map(|call| (call.id.clone(), call)).collect();
    let outputs = input.iter().filter(|item| is(item, "function_call_output"));
    outputs
        .filter_map(|item| {
            let call = calls.get(field(item, "call_id"))?;
            Some(Exchange {
                tool: call.name.clone(),
                args: call.args.clone().ok()?,
                output: field(item, "output").to_string(),
            })
        })
        .collect()
}

/// Cut the tool outputs among the first `seen` items, except the newest that
/// have `keep` bytes together. What the model has not read yet is never cut.
/// Returns true when something was.
pub(crate) fn cut_outputs(input: &mut [Value], seen: usize, keep: usize) -> bool {
    let mut kept = 0;
    let mut changed = false;
    for item in input.iter_mut().take(seen).rev() {
        if !is(item, "function_call_output") {
            continue;
        }
        let size = field(item, "output").len();
        if size <= SHORT {
            continue;
        }
        if kept + size <= keep {
            kept += size;
        } else {
            item["output"] = Value::String(CUT.to_string());
            // Everything older goes too: one cut, one new start of the cache.
            kept = keep;
            changed = true;
        }
    }
    changed
}

/// The text of a message or the summary of a reasoning item.
pub(super) fn text_of(item: &Value) -> String {
    let parts = |list: &str, between: &str| {
        let parts = item.get(list).and_then(Value::as_array).into_iter().flatten();
        let texts: Vec<&str> = parts
            .filter_map(|p| p.get("text").or_else(|| p.get("refusal"))?.as_str())
            .collect();
        texts.join(between)
    };
    match field(item, "type") {
        "message" => parts("content", ""),
        "reasoning" => parts("summary", "\n\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> Head {
        Head {
            model: "test-model".into(),
            effort: "high".into(),
            summary: true,
            cache_key: "argus-review-p".into(),
            instructions: "Review.".into(),
            tools: crate::tools::definitions(),
        }
    }

    fn answer(id: &str, text: &str) -> Value {
        output(&Output {
            id: id.into(),
            text: text.into(),
            ok: true,
        })
    }

    #[test]
    fn a_longer_conversation_starts_with_the_bytes_of_the_shorter_one() {
        let mut input = vec![user_message("one")];
        let first = body(&head(), &input).unwrap();
        input.push(json!({ "type": "reasoning", "id": "r", "encrypted_content": "x", "summary": [] }));
        input.push(answer("c", "two"));
        let second = body(&head(), &input).unwrap();
        assert!(second.starts_with(first.strip_suffix("]}").unwrap()));
        assert!(first.contains(r#""store":false"#) && first.contains("reasoning.encrypted_content"));
        let plain = Head {
            effort: String::new(),
            ..head()
        };
        let sent: Value = serde_json::from_str(&body(&plain, &input).unwrap()).unwrap();
        assert!(sent.get("reasoning").is_none() && sent.get("include").is_none());
        // Such a model reasons all the same, and what it gives then cannot go back.
        input.insert(1, json!({ "type": "reasoning", "id": "s", "summary": [] }));
        input.insert(
            2,
            json!({ "type": "reasoning", "id": "t", "encrypted_content": null, "summary": [] }),
        );
        assert_eq!(body(&head(), &input).unwrap(), second);
    }

    #[test]
    fn calls_are_read_and_open_ones_found() {
        let items = [
            json!({ "type": "function_call", "call_id": "a", "name": "read_file", "arguments": "{\"path\":\"x\"}" }),
            json!({ "type": "function_call", "call_id": "b", "name": "list_changes", "arguments": "" }),
            json!({ "type": "function_call", "call_id": "c", "name": "read_file", "arguments": "{\"pa" }),
            json!({ "type": "function_call", "call_id": "d", "name": "read_file", "arguments": "[]" }),
            answer("a", "fine"),
        ];
        let found = calls(&items);
        assert_eq!(found[0].args, Ok(json!({ "path": "x" })));
        assert_eq!(found[1].args, Ok(json!({})));
        assert!(found[2].args.is_err() && found[3].args.is_err());
        assert_eq!(open_calls(&items), ["b", "c", "d"]);
    }

    #[test]
    fn old_outputs_are_cut_once_and_new_ones_never() {
        let long = "x".repeat(1000);
        let mut input = vec![
            user_message(&long),
            answer("a", &long),
            answer("b", "short"),
            answer("c", &long),
            answer("d", &long),
            answer("unseen", &long),
        ];
        assert!(cut_outputs(&mut input, 5, 1000));
        let outputs: Vec<&str> = input.iter().map(|i| field(i, "output")).collect();
        assert_eq!(outputs, ["", CUT, "short", CUT, &long, &long]);
        assert!(!cut_outputs(&mut input, 5, 1000));
    }
}
