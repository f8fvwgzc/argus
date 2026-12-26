//! What every request of a connected client carries: the tool names, their
//! descriptions and input schemas, and the instructions. A changed byte there
//! costs every user's prompt cache and changes what the model was measured
//! with, so a change must be meant: this test names the bytes.

use serde_json::Value;

/// blake3 of the tool list with the keys of each object in order (as they are
/// sent depends on a feature of serde_json that another crate turns on), and
/// its length.
const TOOLS: (&str, usize) = ("20ac2f431de076fef0a2468b3700a3cb", 4378);
/// The same of the instructions, by the name that the client gives itself.
const INSTRUCTIONS: [(&str, (&str, usize)); 2] = [
    ("t", ("81a87b6342c3eb4b303583f2328a2392", 774)),
    ("codex-mcp-client", ("9269cc73c0c70fcca8df49ebd033548a", 810)),
];

/// JSON text with the keys of every object sorted.
fn sorted(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let fields: std::collections::BTreeMap<&String, &Value> = o.iter().collect();
            let fields: Vec<String> = fields
                .into_iter()
                .map(|(k, v)| format!("{}:{}", Value::from(k.as_str()), sorted(v)))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(sorted).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

#[test]
fn the_tool_list_and_the_instructions_are_the_bytes_they_were() {
    let dir = tempfile::tempdir().unwrap();
    let store = argus_store::Store::open(&dir.path().join("graph.lbug")).unwrap();
    let mut server = argus_mcp::Server::new(Box::new(store), dir.path(), argus_retrieve::IndexOptions::default());
    let mut ask = |method: &str, params: Value| -> Value {
        server
            .handle(&serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .unwrap()["result"]
            .clone()
    };
    let said = INSTRUCTIONS.map(|(client, _)| {
        let hello = ask(
            "initialize",
            serde_json::json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": client, "version": "1" } }),
        );
        hello["instructions"].as_str().unwrap().to_string()
    });
    let list = ask("tools/list", serde_json::json!({}))["tools"].clone();
    let tools = sorted(&list);
    let names: Vec<String> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "search_code_context",
            "trace_execution_flow",
            "analyze_change_impact",
            "find_dependencies",
            "get_relevant_source",
            "get_file_outline",
            "search_symbols",
            "get_architecture_context",
            "recall_memory",
            "retain_memory"
        ],
        "the tool names"
    );
    let print = |text: &str| (argus_core::content_hash(text.as_bytes()), text.len());
    let (hash, len) = print(&tools);
    assert_eq!((hash.as_str(), len), TOOLS, "names, descriptions and schemas\n{tools}");
    for (said, (client, wanted)) in said.iter().zip(INSTRUCTIONS) {
        let (hash, len) = print(said);
        assert_eq!((hash.as_str(), len), wanted, "the instructions for {client}\n{said}");
    }
}
