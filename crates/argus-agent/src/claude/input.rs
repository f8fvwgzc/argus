//! A conversation as messages of the Messages API.
//!
//! **Nothing that was sent is ever changed.** The thinking of a model belongs
//! to the conversation it was made in: its signature covers the instructions,
//! the tools and every earlier message, and a request whose history differs is
//! refused. So old tool outputs cannot be cut here, as they are for the other
//! API. The provider leaves them out instead (context editing): the request
//! carries the whole history and says how many of the newest outputs to keep,
//! which is no change of the history. Argus still decides when, and where the
//! line is. It moves only when a request grew too large, not with every
//! step, as a fixed `keep` would have it: each move makes the provider read
//! the conversation anew instead of from its cache.
//!
//! One change cannot be helped: a new version of Argus may have other
//! instructions or tools, and old reviews go on with them. From then on their
//! requests ask the provider to leave out the thinking that does not fit any
//! more, instead of refusing the request.

use crate::input::{Exchange, Head, Output};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;

/// What the model may write in one answer, its thinking included. Every model
/// that can be picked allows as much.
const MAX_OUTPUT: u32 = 64_000;
/// The models that hand a request they decline to another one, when asked to
/// (platform.claude.com/docs/en/build-with-claude/refusals-and-fallback).
const WITH_FALLBACK: [&str; 8] = [
    "claude-fable-5-2",
    "claude-mythos-5-2",
    "claude-fable-5-1",
    "claude-mythos-5-1",
    "claude-fable-5",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-5",
];
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const CONTEXT_BETA: &str = "context-management-2025-06-27";
/// After how many bytes of a question a block of it ends, with its line.
const BLOCK: usize = 8_000;
const BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";

/// The body of a request. The provider reads the tools first, then `system`,
/// then the messages, whatever the order here.
#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    max_tokens: u32,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fallbacks: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context_management: Option<Value>,
    system: Value,
    tools: Vec<Value>,
    messages: Vec<Value>,
}

/// Models before 4.6 only think with a fixed budget, which is not asked for.
fn adapts(model: &str) -> bool {
    let before = ["claude-2", "claude-3", "-4-0", "-4-1", "-4-2", "-4-5"];
    !before.iter().any(|old| model.contains(old))
}

/// Whether `model` is one of those above, by its name alone or with the day of
/// its version. `claude-opus-5-4` is another model than `claude-opus-5`.
fn hands_over(model: &str) -> bool {
    let day = |rest: &str| rest.len() == 9 && rest.starts_with('-') && rest[1..].bytes().all(|b| b.is_ascii_digit());
    let mut known = WITH_FALLBACK.iter().filter_map(|name| model.strip_prefix(name));
    known.any(|rest| rest.is_empty() || day(rest))
}

/// Everything up to here is read from the cache by the next request.
fn marked() -> Value {
    json!({ "type": "ephemeral" })
}

/// Mark where the cache is read and written, beside the instructions with the
/// tools, which every conversation shares. The end of this one is marked, and
/// the end of the request before: the provider looks for what it has only some
/// blocks back from a mark, and an answer with many calls is longer than that.
/// A long question brings two marks of its own, and four is what the API takes.
fn mark(messages: &mut [Value]) {
    let own = messages
        .iter()
        .filter_map(|message| message["content"].as_array())
        .flatten();
    let own = own.filter(|block| block.get("cache_control").is_some()).count();
    let asked = messages.iter_mut().rev().filter(|message| message["role"] == "user");
    for message in asked.take(if own == 0 { 2 } else { 1 }) {
        if let Some(block) = message["content"].as_array_mut().and_then(|blocks| blocks.last_mut()) {
            block["cache_control"] = marked();
        }
    }
}

/// The same tools as for the other API, in the words of this one. The input of
/// a call comes as it is written, not checked by the provider: a call whose
/// input is no JSON gets an error for an answer.
fn tools(definitions: &[Value]) -> Vec<Value> {
    let tool = |t: &Value| {
        json!({
            "name": t["name"],
            "description": t["description"],
            "eager_input_streaming": true,
            "input_schema": t["parameters"],
        })
    };
    definitions.iter().map(tool).collect()
}

/// What the API has for the instructions.
fn system(head: &Head) -> Value {
    json!([{ "type": "text", "text": head.instructions, "cache_control": marked() }])
}

/// Fingerprint of what every thinking of a conversation is bound to.
pub(crate) fn start_of(head: &Head) -> String {
    argus_core::content_hash(json!([system(head), tools(&head.tools)]).to_string().as_bytes())
}

/// How the model thinks. With `retold` some of what it thought before is bound
/// to another start of the conversation.
fn thinking(retold: bool) -> Value {
    let mut thinking = json!({ "type": "adaptive", "display": "summarized" });
    if retold {
        thinking["block_binding"] = json!({ "prefix_mismatch_behavior": "drop_block" });
    }
    thinking
}

/// The request, and what it uses of the beta.
pub(crate) fn body(
    head: &Head,
    input: &[Value],
    cleared: usize,
    retold: bool,
) -> serde_json::Result<(String, Vec<&'static str>)> {
    let mut betas = Vec::new();
    let thinks = adapts(&head.model);
    if thinks && retold {
        betas.push(BINDING_BETA);
    }
    let fallback = hands_over(&head.model);
    if fallback {
        betas.push(FALLBACK_BETA);
    }
    let context_management = (cleared > 0).then(|| {
        betas.push(CONTEXT_BETA);
        let of = |uses: usize| json!({ "type": "tool_uses", "value": uses });
        let keep = results(input).count().saturating_sub(cleared);
        json!({ "edits": [{ "type": "clear_tool_uses_20250919", "trigger": of(cleared), "keep": of(keep) }] })
    });
    let mut messages = input.to_vec();
    mark(&mut messages);
    let json = serde_json::to_string(&Request {
        model: &head.model,
        max_tokens: MAX_OUTPUT,
        stream: true,
        thinking: thinks.then(|| thinking(retold)),
        output_config: (!head.effort.is_empty()).then(|| json!({ "effort": head.effort })),
        fallbacks: fallback.then_some("default"),
        context_management,
        system: system(head),
        tools: tools(&head.tools),
        messages,
    })?;
    Ok((json, betas))
}

pub(crate) fn user_message(text: &str) -> Value {
    json!({ "role": "user", "content": [{ "type": "text", "text": text }] })
}

/// A question with the whole talk before it. The cache keeps whole blocks, up
/// to a mark, so one block would be new with every message: the text is cut at
/// places that depend only on what stands before them, and a longer text with
/// the same start has the same blocks. Its end, the rules and the new message,
/// is another one every time: of the last two cuts one lies before it.
pub(crate) fn question(text: &str) -> Value {
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some(line) = rest
        .as_bytes()
        .get(BLOCK..)
        .and_then(|b| b.iter().position(|b| *b == b'\n'))
    {
        let (block, after) = rest.split_at(BLOCK + line + 1);
        if after.trim().is_empty() {
            // The API refuses a block without a word.
            break;
        }
        blocks.push(json!({ "type": "text", "text": block }));
        rest = after;
    }
    for block in blocks.iter_mut().rev().take(2) {
        block["cache_control"] = marked();
    }
    blocks.push(json!({ "type": "text", "text": rest }));
    json!({ "role": "user", "content": blocks })
}

/// The outputs of one turn: the API wants them together, right after the calls.
pub(crate) fn outputs(outputs: &[Output]) -> Value {
    let block = |output: &Output| {
        let mut block = json!({ "type": "tool_result", "tool_use_id": output.id, "content": output.text });
        if !output.ok {
            block["is_error"] = true.into();
        }
        block
    };
    json!({ "role": "user", "content": outputs.iter().map(block).collect::<Vec<_>>() })
}

fn blocks<'a>(message: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> {
    let blocks = message["content"].as_array().into_iter().flatten();
    blocks.filter(move |block| block["type"] == kind)
}

fn results(input: &[Value]) -> impl Iterator<Item = &Value> {
    input.iter().flat_map(|message| blocks(message, "tool_result"))
}

/// The ids of the calls without an output: only the last message can have any,
/// as outputs are stored together.
pub(crate) fn open_calls(input: &[Value]) -> Vec<String> {
    let calls = input.last().into_iter().flat_map(|message| blocks(message, "tool_use"));
    calls
        .filter_map(|call| call["id"].as_str())
        .map(str::to_string)
        .collect()
}

/// The calls with an output, in the order of these. A call whose arguments
/// could not be read had an error for an answer.
pub(crate) fn exchanges(input: &[Value]) -> Vec<Exchange> {
    let calls = input.iter().flat_map(|message| blocks(message, "tool_use"));
    let calls: HashMap<&str, &Value> = calls.filter_map(|call| Some((call["id"].as_str()?, call))).collect();
    let exchange = |result: &Value| {
        let call = calls.get(result["tool_use_id"].as_str()?)?;
        Some(Exchange {
            tool: call["name"].as_str()?.to_string(),
            args: call["input"].clone(),
            output: result["content"].as_str()?.to_string(),
        })
    };
    results(input).filter_map(exchange).collect()
}

/// How many of the oldest outputs in `input` to leave out so that the newest
/// that have `keep` bytes together stay.
pub(crate) fn clearable(input: &[Value], keep: usize) -> usize {
    let sizes: Vec<usize> = results(input)
        .map(|result| result["content"].as_str().map_or(0, str::len))
        .collect();
    let mut kept = 0;
    let stay = sizes.iter().rev().take_while(|size| {
        kept += **size;
        kept <= keep
    });
    sizes.len() - stay.count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(model: &str, effort: &str) -> Head {
        Head {
            model: model.into(),
            effort: effort.into(),
            summary: true,
            cache_key: String::new(),
            instructions: "Review.".into(),
            tools: crate::tools::definitions(),
        }
    }

    fn sent(head: &Head, input: &[Value], cleared: usize) -> (Value, Vec<&'static str>) {
        let (json, betas) = body(head, input, cleared, false).unwrap();
        (serde_json::from_str(&json).unwrap(), betas)
    }

    fn turn(id: &str, size: usize) -> [Value; 2] {
        let output = Output {
            id: id.into(),
            text: "x".repeat(size),
            ok: true,
        };
        let call = json!({ "type": "tool_use", "id": id, "name": "read_file", "input": {} });
        [json!({ "role": "assistant", "content": [call] }), outputs(&[output])]
    }

    #[test]
    fn every_model_is_asked_only_for_what_it_knows() {
        let input = [user_message("one")];
        let (new, betas) = sent(&head("claude-opus-5-5", "high"), &input, 0);
        assert_eq!(new["thinking"], json!({ "type": "adaptive", "display": "summarized" }));
        assert_eq!(new["output_config"], json!({ "effort": "high" }));
        assert_eq!((&new["fallbacks"], betas), (&json!("default"), vec![FALLBACK_BETA]));
        for field in ["temperature", "tool_choice", "context_management"] {
            assert!(new.get(field).is_none(), "{field}");
        }
        let (small, betas) = sent(&head("claude-haiku-5-5", ""), &input, 0);
        assert!(small.get("thinking").is_some() && small.get("output_config").is_none());
        assert!(small.get("fallbacks").is_none() && betas.is_empty());
        for old in [
            "claude-haiku-4-5-20251001",
            "claude-opus-4-5",
            "claude-opus-4-1",
            "claude-sonnet-4-20250514",
        ] {
            assert!(sent(&head(old, ""), &input, 0).0.get("thinking").is_none(), "{old}");
        }
        for new in [
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "claude-opus-4-8",
            "claude-fable-5-2",
        ] {
            assert!(sent(&head(new, ""), &input, 0).0.get("thinking").is_some(), "{new}");
        }
    }

    #[test]
    fn a_fallback_is_asked_for_where_there_is_one() {
        for (model, has) in [
            ("claude-opus-5-5", true),
            ("claude-opus-5", true),
            ("claude-opus-5-20260401", true),
            ("claude-fable-5", true),
            ("claude-fable-5-1", true),
            ("claude-sonnet-5-5", true),
            ("claude-sonnet-5", false),
            ("claude-mythos-5", false),
            ("claude-haiku-5-5", false),
            ("claude-opus-4-8", false),
            ("claude-opus-5-9", false),
            ("claude-opus-50", false),
        ] {
            let (json, betas) = sent(&head(model, ""), &[user_message("one")], 0);
            assert_eq!(json.get("fallbacks").is_some(), has, "{model}");
            assert_eq!(betas.contains(&FALLBACK_BETA), has, "{model}");
        }
    }

    #[test]
    fn thinking_after_other_instructions_is_left_out_by_the_provider() {
        let input = [user_message("one")];
        let (new, old) = (head("claude-haiku-5-5", ""), head("claude-haiku-4-5", ""));
        let (json, betas) = body(&new, &input, 0, true).unwrap();
        let json: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            json["thinking"],
            json!({
                "type": "adaptive", "display": "summarized",
                "block_binding": { "prefix_mismatch_behavior": "drop_block" },
            })
        );
        assert_eq!(betas, [BINDING_BETA]);
        // A model that does not think so has nothing to leave out.
        let (json, betas) = body(&old, &input, 0, true).unwrap();
        assert!(!json.contains("block_binding") && betas.is_empty());

        let other = Head {
            instructions: "Review!".into(),
            ..new.clone()
        };
        assert_eq!(start_of(&new), start_of(&old));
        assert_ne!(start_of(&new), start_of(&other));
    }

    #[test]
    fn the_next_question_finds_the_talk_before_it_in_the_cache() {
        let said: String = (0..700)
            .map(|i| format!("Ada:\nMessage {i}, \u{e9}t\u{e9}.\n\n"))
            .collect();
        let ask = |talk: &str, new: &str| format!("{}\n</conversation>\n\nRules\n\n{new}\n", talk.trim_end());
        let (first, second) = (ask(&said, "Why?"), ask(&(said.clone() + "Bob:\nWhy?\n\n"), "And now?"));
        let blocks = |text: &str| {
            let (json, _) = sent(&head("claude-opus-5-5", ""), &[question(text)], 0);
            assert!(json.to_string().matches("cache_control").count() <= 4);
            json["messages"][0]["content"].as_array().unwrap().clone()
        };
        let text = |block: &Value| block["text"].as_str().unwrap().to_string();
        let marked = |block: &Value| block.get("cache_control").is_some();
        for whole in [&first, &second] {
            let all: String = blocks(whole).iter().map(text).collect();
            assert_eq!(&all, whole);
        }
        let (a, b) = (blocks(&first), blocks(&second));
        let same = a.iter().zip(&b).take_while(|(a, b)| text(a) == text(b)).count();
        let kept = a[..same].iter().rposition(marked).expect("a mark in what stays");
        let length: usize = a[..=kept].iter().map(|b| text(b).len()).sum();
        assert!(length + 2 * BLOCK > said.len(), "{length} of {}", said.len());

        // A short one is one block, and none is without a word.
        assert_eq!(question("Why?\n"), user_message("Why?\n"));
        let blank = "x".repeat(BLOCK) + "\n\n\n";
        assert_eq!(question(&blank), user_message(&blank));
        let other = crate::input::Form::Responses.question(&first);
        assert_eq!(other["content"][0]["text"], first);
    }

    #[test]
    fn the_tools_and_the_ends_of_this_request_and_the_last_are_marked_and_nothing_else_changes() {
        let head = head("claude-opus-5-5", "high");
        let mut input = vec![user_message("one")];
        let (first, _) = sent(&head, &input, 0);
        input.extend(turn("a", 3));
        let (second, _) = sent(&head, &input, 0);
        input.extend(turn("b", 3));
        let (third, _) = sent(&head, &input, 0);
        let marks = |body: &Value| body.to_string().matches("cache_control").count();
        assert_eq!([&first, &second, &third].map(marks), [2, 3, 3]);
        for at in [2, 4] {
            assert_eq!(third["messages"][at]["content"][0]["cache_control"], marked());
        }
        assert_eq!(third["messages"].as_array().unwrap()[..2], input[..2]);
        for part in ["system", "tools"] {
            assert_eq!(first[part], second[part]);
        }
        let tool = &first["tools"][2];
        assert_eq!(
            (&tool["name"], &tool["eager_input_streaming"]),
            (&json!("read_file"), &json!(true))
        );
        assert_eq!(tool["input_schema"]["required"], json!(["path"]));
    }

    #[test]
    fn old_outputs_are_left_out_by_the_provider_from_a_line_that_stays() {
        let mut input = vec![user_message("one")];
        for (id, size) in [("a", 900), ("b", 10), ("c", 900), ("d", 80)] {
            input.extend(turn(id, size));
        }
        assert_eq!(clearable(&input, 1000), 1);
        assert_eq!(clearable(&input, 100), 3);
        assert_eq!(clearable(&input, 0), 4);
        assert_eq!(clearable(&input[..3], 10_000), 0);

        let head = head("claude-haiku-5-5", "");
        let keep = |body: &Value| body["context_management"]["edits"][0]["keep"]["value"].clone();
        let (before, betas) = sent(&head, &input, 3);
        assert_eq!((keep(&before), betas), (json!(1), vec![CONTEXT_BETA]));
        input.extend(turn("e", 5));
        let (after, _) = sent(&head, &input, 3);
        assert_eq!(keep(&after), json!(2), "the same three are left out");
        let text = |message: &Value| message["content"][0]["content"].clone();
        let history = after["messages"].as_array().unwrap();
        assert_eq!(history.len(), input.len());
        for (sent, kept) in history.iter().zip(&input) {
            assert_eq!(text(sent), text(kept), "the history is whole");
        }
    }

    #[test]
    fn calls_without_an_output_are_found_in_the_last_message() {
        let mut input = vec![user_message("one")];
        input.extend(turn("a", 3));
        assert!(open_calls(&input).is_empty());
        input.push(turn("b", 3)[0].clone());
        assert_eq!(open_calls(&input), ["b"]);
    }
}
