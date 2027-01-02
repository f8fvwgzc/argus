//! The models of this computer in the list of models that Codex asks for.

use crate::ask::compact_at;
use crate::settings::Model;
use serde_json::{json, Map, Value};

/// What a local model is told instead of the long instructions that are written for GPT. A small
/// window has no room for those, and a small model does not follow them.
pub(crate) const INSTRUCTIONS: &str =
    "You are a coding agent. You work in the user's folder, which <environment_context> names, \
by calling tools.

- Do what the user asks, step by step, until it is done. A question gets an answer, and no change of files.
- Look before you change something: read the files with `exec_command` (`rg`, `ls`, `sed -n '1,120p' file`). Never \
guess what is in a file.
- Change files with `apply_patch`, in small patches. Copy the lines around a change exactly as they are in the file.
- After a change run the tests or the build, and repair what broke.
- Call one tool, read what it gave, then decide the next step. When a call fails, read the error and change the call.
- Leave alone what the user did not ask for. Do not commit, push or delete unless they ask.
- At the end say in a few sentences what you changed and how you checked it, and what you did not do.";

/// Of what a tool gives, so many tokens go to the model at most: a part of its window.
fn output_limit(model: &Model) -> u32 {
    (model.prompt() / 8).clamp(1_000, 10_000)
}

/// The levels of thinking of `model`, with what each is in Codex's menu.
fn levels(model: &Model) -> &'static [(&'static str, &'static str)] {
    match model.thinks {
        true => &[("low", "Answers at once"), ("medium", "Thinks before it answers")],
        false => &[("medium", "As the model is")],
    }
}

fn name(model: &Model) -> String {
    format!("{} (this computer)", model.name)
}

const ABOUT: &str = "An open-weight model that runs on this computer.";

/// `model` for Argus's own agent.
pub(crate) fn near(model: &Model) -> argus_providers::Near {
    argus_providers::Near {
        model: argus_providers::Model {
            id: model.slug(),
            name: model.name.clone(),
            effort: "medium".into(),
            efforts: levels(model).iter().map(|(level, _)| level.to_string()).collect(),
        },
        window: model.prompt().into(),
    }
}

/// `model` among the models of a provider.
pub(crate) fn of_provider(model: &Model) -> Value {
    json!(argus_providers::Model {
        id: model.slug(),
        name: name(model),
        effort: "medium".into(),
        efforts: levels(model).iter().map(|(level, _)| level.to_string()).collect(),
    })
}

/// `model` among the models that a chat can have. They stand in a group of their own.
pub(crate) fn of_chats(model: &Model) -> Value {
    let levels = levels(model).iter();
    let levels: Vec<Value> = levels
        .map(|(level, text)| json!({ "id": level, "text": text }))
        .collect();
    json!({
        "id": model.slug(),
        "name": model.name,
        "description": "",
        "efforts": levels,
        "effort": "medium",
        "default": false,
        "agent": "argus",
        "window": model.prompt(),
    })
}

/// The entry for `model`. It begins as a copy of `other`, one that the provider sent: what this
/// Codex needs in an entry is in there, whatever its version.
fn entry(model: &Model, other: &Map<String, Value>, priority: i64) -> Value {
    let mut entry = other.clone();
    let window = model.prompt();
    let levels = levels(model).iter();
    let levels: Vec<Value> = levels
        .map(|(level, text)| json!({ "effort": level, "description": text }))
        .collect();
    let own = json!({
        "slug": model.slug(),
        "display_name": name(model),
        "description": ABOUT,
        "default_reasoning_level": "medium",
        "supported_reasoning_levels": levels,
        "shell_type": "unified_exec",
        "visibility": "list",
        "supported_in_api": true,
        "priority": priority,
        "availability_nux": null,
        "upgrade": null,
        "base_instructions": INSTRUCTIONS,
        "model_messages": { "instructions_template": INSTRUCTIONS },
        "include_skills_usage_instructions": false,
        "include_plugin_usage_instructions": false,
        "include_apps_usage_instructions": false,
        "default_reasoning_summary": "none",
        "support_verbosity": false,
        "default_verbosity": null,
        "apply_patch_tool_type": "freeform",
        "web_search_tool_type": "text",
        "truncation_policy": { "mode": "tokens", "limit": output_limit(model) },
        "supports_parallel_tool_calls": false,
        "supports_image_detail_original": false,
        "context_window": window,
        "max_context_window": window,
        "auto_compact_token_limit": compact_at(model),
        "effective_context_window_percent": 100,
        "experimental_supported_tools": [],
        "input_modalities": ["text"],
        "supports_search_tool": false,
        "tool_mode": "direct",
    });
    // What belongs to the other model, and is nothing that an entry needs.
    for key in [
        "additional_speed_tiers",
        "service_tiers",
        "default_service_tier",
        "available_access_programs",
        "guardian",
        "comp_hash",
        "supports_experimental_context",
        "use_responses_lite",
        "supports_reasoning_effort_updates",
        "node_repl_auto_review_required",
        "node_repl_disabled",
        "auto_review_model_override",
        "model_specialty",
        "multi_agent_version",
        "multi_agent_reasoning_effort",
        "multi_agent_tools_in_code_mode",
        "code_mode_all_tools_schema",
        "deferred_message_user_tools",
        "defer_environment_context",
        "defer_skill_tools",
        "skill_catalog_layout",
    ] {
        entry.shift_remove(key);
    }
    if let Value::Object(own) = own {
        entry.extend(own);
    }
    Value::Object(entry)
}

/// `list`, the list that the provider sent, with `models` behind its own. Every byte of it stays.
/// `None` when it is not Codex's list.
pub(crate) fn with_models(list: &[u8], models: &[Model]) -> Option<Vec<u8>> {
    let parsed: Value = serde_json::from_slice(list).ok()?;
    let there = parsed["models"].as_array()?;
    let other = there
        .iter()
        .rev()
        .find(|entry| entry["visibility"] == "list" && entry["slug"].is_string())?;
    let other = other.as_object()?;
    let last = there
        .iter()
        .filter_map(|entry| entry["priority"].as_i64())
        .max()
        .unwrap_or(0);
    let mut entries = String::new();
    for (at, model) in models.iter().enumerate() {
        entries.push(',');
        entries.push_str(&entry(model, other, last + 1 + at as i64).to_string());
    }
    let end = end_of_models(list)?;
    Some([&list[..end], entries.as_bytes(), &list[end..]].concat())
}

/// Where the list `models` of the object in `text` ends: the place of its `]`.
fn end_of_models(text: &[u8]) -> Option<usize> {
    let (mut depth, mut at, mut name, mut inside) = (0, 0, None, false);
    while at < text.len() {
        match text[at] {
            b'"' => {
                let begin = at + 1;
                at = begin;
                while *text.get(at)? != b'"' {
                    at += if text[at] == b'\\' { 2 } else { 1 };
                }
                name = Some(&text[begin..at]);
            }
            b'[' | b'{' => {
                depth += 1;
                inside |= depth == 2 && text[at] == b'[' && name == Some(b"models".as_slice());
            }
            b']' if inside && depth == 2 => return Some(at),
            b']' | b'}' => depth -= 1,
            b',' if depth == 1 => name = None,
            _ => {}
        }
        at += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        Model {
            id: "qwen3-4b".into(),
            name: "Qwen3 4B".into(),
            file: "/m/q.gguf".into(),
            window: 16_384,
            reply: 4_096,
            thinks: true,
            ..Model::default()
        }
    }

    #[test]
    fn the_list_keeps_every_byte_and_gets_the_models() {
        let list = br#"{ "etag":"x]", "models" : [{"slug":"gpt-6","visibility":"list","priority":3,"later_field":{"a":[1]},"comp_hash":"3","model_messages":{"instructions_template":"long"}},
 {"slug":"codex-auto-review","visibility":"hide","priority":9}] , "more":["models",[1]] }"#;
        let with = with_models(list, &[model(), model()]).unwrap();
        let text = String::from_utf8(with.clone()).unwrap();
        assert!(text.starts_with(std::str::from_utf8(&list[..list.len() - 30]).unwrap()));
        assert!(text.ends_with(r#"}] , "more":["models",[1]] }"#));
        let parsed: Value = serde_json::from_slice(&with).unwrap();
        let entries = parsed["models"].as_array().unwrap();
        assert_eq!(entries.len(), 4);
        let own = &entries[2];
        assert_eq!((&own["slug"], &own["priority"]), (&json!("local/qwen3-4b"), &json!(10)));
        assert_eq!(
            (&own["context_window"], &own["auto_compact_token_limit"]),
            (&json!(16_384), &json!(13_107))
        );
        // What a later Codex may need is there, and nothing that is GPT's.
        assert_eq!(own["later_field"], json!({ "a": [1] }));
        assert!(own.get("comp_hash").is_none());
        assert_eq!(own["model_messages"]["instructions_template"], INSTRUCTIONS);
        assert_eq!(entries[3]["priority"], json!(11));
    }

    #[test]
    fn what_is_not_the_list_of_codex_stays() {
        for other in [
            r#"{"object":"list","data":[{"id":"gpt-6"}]}"#,
            r#"{"models":[]}"#,
            r#"{"models":{"a":1}}"#,
            r#"{"error":"no"}"#,
            "<html>",
            r#"{"models":[{"slug":"gpt-6","visibility":"list"}"#,
        ] {
            assert_eq!(with_models(other.as_bytes(), &[model()]), None, "{other}");
        }
    }
}
