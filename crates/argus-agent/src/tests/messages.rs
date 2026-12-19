//! What the stand-in provider says as the Messages API of Anthropic: the
//! events of a stream, as the API sends them.

use super::support::{event, Got, Lab, Turn, KEY};
use serde_json::{json, Value};

pub(crate) const CLAUDE: &str = "claude-opus-5-5";

/// Connect the Anthropic API to the stand-in; returns the choice of its model.
pub(crate) fn claude(lab: &Lab) -> Value {
    let base_url = lab.provider.base_url.strip_suffix("/v1").unwrap();
    let models = json!([{ "id": CLAUDE, "effort": "high" }]);
    lab.set(
        "providers/anthropic",
        json!({ "api_key": KEY, "base_url": base_url, "models": models }),
    );
    json!({ "provider": "anthropic", "model": CLAUDE, "effort": "high" })
}

/// Thinking with a text and a signature that must come back as they are.
pub(crate) fn thinking(text: &str) -> Value {
    json!({ "type": "thinking", "thinking": text, "signature": "Eq+/opaque\u{e9}==" })
}

pub(crate) fn text(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

/// The same call as `support::call` makes, in the words of this API.
pub(crate) fn tool_use(call: Value) -> Value {
    let input: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
    json!({ "type": "tool_use", "id": call["call_id"], "name": call["name"], "input": input })
}

/// The events of `blocks`, each in two pieces where it has a text.
pub(crate) fn blocks_of(blocks: &[Value]) -> String {
    let mut out = String::new();
    for (i, block) in blocks.iter().enumerate() {
        let mut start = block.clone();
        let mut deltas = Vec::new();
        let mut halves = |whole: &str, kind: &str, field: &str| {
            let middle = (0..=whole.len() / 2)
                .rev()
                .find(|at| whole.is_char_boundary(*at))
                .unwrap();
            for part in [&whole[..middle], &whole[middle..]] {
                deltas.push(json!({ "type": kind, field: part }));
            }
        };
        match block["type"].as_str().unwrap() {
            "text" => {
                halves(block["text"].as_str().unwrap(), "text_delta", "text");
                start["text"] = "".into();
            }
            "thinking" => {
                halves(block["thinking"].as_str().unwrap(), "thinking_delta", "thinking");
                deltas.push(json!({ "type": "signature_delta", "signature": block["signature"] }));
                start["thinking"] = "".into();
                start["signature"] = "".into();
            }
            "tool_use" => {
                let input = match &block["input"] {
                    // Not JSON: sent as it is.
                    Value::String(raw) => raw.clone(),
                    input => input.to_string(),
                };
                halves(&input, "input_json_delta", "partial_json");
                start["input"] = json!({});
            }
            _ => {}
        }
        out += &event(json!({ "type": "content_block_start", "index": i, "content_block": start }));
        for delta in deltas {
            out += &event(json!({ "type": "content_block_delta", "index": i, "delta": delta }));
        }
        out += &event(json!({ "type": "content_block_stop", "index": i }));
    }
    out
}

pub(crate) fn begin(model: &str, [new, written, read]: [i64; 3]) -> String {
    event(json!({ "type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": model, "content": [],
        "stop_reason": null, "stop_sequence": null,
        "usage": {
            "input_tokens": new, "cache_creation_input_tokens": written,
            "cache_read_input_tokens": read, "output_tokens": 1,
        },
    } }))
}

pub(crate) fn end(stop: Value, usage: Value) -> String {
    let mut delta = stop;
    delta["stop_sequence"] = Value::Null;
    event(json!({ "type": "message_delta", "delta": delta, "usage": usage }))
        + &event(json!({ "type": "message_stop" }))
}

/// An answer that ends for the reason `stop`. It read 1000 tokens, 800 of
/// them from the cache and 150 into it, and wrote 50.
pub(crate) fn ends(blocks: &[Value], stop: &str) -> Turn {
    let usage = json!({ "output_tokens": 50, "output_tokens_details": { "thinking_tokens": 10 } });
    let end = end(json!({ "stop_reason": stop }), usage);
    Turn::Stream(begin(CLAUDE, [50, 150, 800]) + &blocks_of(blocks) + &end)
}

pub(crate) fn turn(blocks: &[Value]) -> Turn {
    let calls = blocks.iter().any(|b| b["type"] == "tool_use");
    ends(blocks, if calls { "tool_use" } else { "end_turn" })
}

/// The outputs of tools in a request, in order.
pub(crate) fn results(got: &Got) -> Vec<Value> {
    let body = got.json();
    let messages = body["messages"].as_array().unwrap().iter();
    let blocks = messages.flat_map(|m| m["content"].as_array().unwrap());
    blocks.filter(|b| b["type"] == "tool_result").cloned().collect()
}

/// The messages of a request without its marks for the cache.
pub(crate) fn history(got: &Got) -> Vec<Value> {
    let mut messages = got.json()["messages"].as_array().unwrap().clone();
    for block in messages.iter_mut().flat_map(|m| m["content"].as_array_mut().unwrap()) {
        block.as_object_mut().unwrap().shift_remove("cache_control");
    }
    messages
}
