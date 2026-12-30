//! The tools without the memory, for an agent that works for a team's workspace: others wrote
//! a part of what it is told and read what it answers. What the user's agents learned is not
//! told to them, and what they say does not become a fact.

use serde_json::Value;

/// The tools for what earlier sessions learned.
pub const MEMORY_TOOLS: [&str; 2] = ["recall_memory", "retain_memory"];
/// What the instructions say of them.
const SENTENCE: &str = "`recall_memory` returns decisions and conventions from earlier sessions; \
                        `retain_memory` stores one at the end of a task. ";
/// Said to a call of one of them all the same.
pub const MEMORY_CLOSED: &str = "The memory of this computer is closed here.\n";

/// An answer of [`crate::reply`] that says nothing of the memory: neither the list of the tools
/// nor the instructions do.
pub fn without_memory(mut answer: Value) -> Value {
    if let Some(tools) = answer.pointer_mut("/result/tools").and_then(Value::as_array_mut) {
        tools.retain(|tool| !tool["name"].as_str().is_some_and(|name| MEMORY_TOOLS.contains(&name)));
    }
    if let Some(Value::String(told)) = answer.pointer_mut("/result/instructions") {
        *told = told.replacen(SENTENCE, "", 1);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{reply, tools};
    use serde_json::json;

    #[test]
    fn neither_the_list_nor_the_instructions_name_the_memory() {
        let ask = |message: Value| reply(&message, &mut |_, _| unreachable!()).unwrap();
        for client in ["codex-mcp-client", "claude-code"] {
            let begin = json!({ "id": 1, "method": "initialize", "params": { "clientInfo": { "name": client } } });
            let told = ask(begin);
            assert!(told.to_string().contains("retain_memory"), "{told}");
            let less = without_memory(told).to_string();
            assert!(
                !less.contains("_memory") && !less.contains("earlier sessions"),
                "{less}"
            );
            assert!(less.contains("search_code_context") && less.contains("Read raw files only for lines"));
        }
        let list = without_memory(ask(json!({ "id": 2, "method": "tools/list" })));
        let names = list["result"]["tools"].as_array().unwrap().iter();
        let names: Vec<&str> = names.map(|tool| tool["name"].as_str().unwrap()).collect();
        let all = tools();
        let expected = all.iter().map(|tool| tool.name).filter(|name| !name.contains("memory"));
        assert_eq!(names, expected.collect::<Vec<_>>());
        assert_eq!(names.len(), all.len() - MEMORY_TOOLS.len());
        // Another answer stays as it is.
        let ping = ask(json!({ "id": 3, "method": "ping" }));
        assert_eq!(without_memory(ping.clone()), ping);
    }
}
