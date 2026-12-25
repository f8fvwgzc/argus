//! The server over its real transport: JSON lines in, JSON lines out.
use argus_mcp::{tools, Server, INSTRUCTIONS};
use argus_retrieve::IndexOptions;
use argus_store::Store;
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A server over a private copy of the mixed-language fixture.
fn server() -> (tempfile::TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot"),
        &root,
    );
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    let mut server = Server::new(Box::new(store), &root, IndexOptions::default());
    server.fresh_for = Duration::ZERO;
    // These tests create a file and ask about it at once.
    server.listing_for = Duration::ZERO;
    (dir, server)
}

fn exchange(server: &mut Server, messages: &[Value]) -> Vec<Value> {
    let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
    let mut out = Vec::new();
    server.serve(input.as_bytes(), &mut out).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn call(server: &mut Server, id: u64, name: &str, args: Value) -> (String, bool) {
    let answers = exchange(
        server,
        &[json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": args } })],
    );
    let result = &answers[0]["result"];
    (
        result["content"][0]["text"].as_str().unwrap().to_string(),
        result["isError"].as_bool().unwrap(),
    )
}

#[test]
fn handshake_listing_and_errors() {
    let (_dir, mut server) = server();
    let answers = exchange(
        &mut server,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } } }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "no/such" }),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "nope", "arguments": {} } }),
        ],
    );
    assert_eq!(answers.len(), 5, "a notification gets no answer: {answers:?}");
    let init = &answers[0]["result"];
    assert_eq!(init["protocolVersion"], "2025-06-18");
    assert_eq!(init["serverInfo"]["name"], "argus");
    assert_eq!(init["instructions"], INSTRUCTIONS);
    assert!(init["capabilities"]["tools"].is_object());
    let tools = answers[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 10);
    // A client that cannot ask its user runs only tools that say they are harmless.
    for tool in tools {
        let hints = &tool["annotations"];
        assert_eq!(hints["readOnlyHint"], tool["name"] != "retain_memory", "{tool}");
        assert!(
            hints["readOnlyHint"] == true || hints["destructiveHint"] == false,
            "{tool}"
        );
        assert_eq!(hints["openWorldHint"], false, "{tool}");
    }
    assert_eq!(answers[2], json!({ "jsonrpc": "2.0", "id": 3, "result": {} }));
    assert_eq!(answers[3]["error"]["code"], -32601);
    assert_eq!(answers[4]["result"]["isError"], true);

    // A version the server does not know is answered with one it does.
    let other = exchange(
        &mut server,
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "1999-01-01" } })],
    );
    assert_eq!(other[0]["result"]["protocolVersion"], "2025-06-18");

    // Broken input is answered, not fatal.
    let mut out = Vec::new();
    server.serve("{not json\n\n".as_bytes(), &mut out).unwrap();
    let broken: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(broken["error"]["code"], -32700);
}

#[test]
fn what_every_session_pays_for_the_tools_stays_small() {
    // The tool list and the instructions are part of every session's prompt.
    let listing: Vec<Value> = tools()
        .iter()
        .map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.input_schema }))
        .collect();
    let tokens = argus_retrieve::budget::count(&serde_json::to_string(&listing).unwrap())
        + argus_retrieve::budget::count(INSTRUCTIONS);
    assert!(
        tokens <= 1300,
        "tool list plus instructions cost {tokens} tokens; keep descriptions short"
    );
    for t in tools() {
        assert!(
            t.description.len() <= 130 && !t.description.contains('\n'),
            "{}: one short line",
            t.name
        );
        assert!(
            INSTRUCTIONS.contains(&format!("`{}`", t.name)),
            "the instructions do not mention `{}`",
            t.name
        );
    }
    // Every tool the instructions name exists.
    let names: Vec<&str> = tools().iter().map(|t| t.name).collect();
    for (i, part) in INSTRUCTIONS.split('`').enumerate() {
        if i % 2 == 1 {
            assert!(
                names.contains(&part),
                "the instructions name `{part}`, which is not a tool"
            );
        }
    }
}

#[test]
fn code_tools_answer_compactly_and_end_with_the_commit() {
    let (_dir, mut server) = server();
    let mut in_session = |tool: &str, args: Value| server.call_in(Some("s"), tool, &args).unwrap();
    let pack = in_session(
        "search_code_context",
        json!({ "question": "create_order must validate the payload" }),
    );
    assert!(
        pack.contains("## Start here") && pack.contains("def create_order(payload: dict):"),
        "{pack}"
    );
    assert!(
        argus_retrieve::budget::count(&pack) <= 1500,
        "{}",
        argus_retrieve::budget::count(&pack)
    );

    // The source was just shown: asking for it again costs one line.
    let again = in_session("get_relevant_source", json!({ "symbols": ["create_order"] }));
    assert!(
        again.contains("orders_api.routes.create_order  (source returned earlier in this session, unchanged"),
        "{again}"
    );
    assert!(!again.contains("def create_order"), "{again}");
    // Another symbol is returned in full, once.
    let first = in_session("get_relevant_source", json!({ "symbols": ["insert_order"] }));
    assert!(first.contains("orders_api/repo.py:13-20  function orders_api.repo.insert_order\n```\ndef insert_order(customer_id, total):"), "{first}");
    let second = in_session("get_relevant_source", json!({ "symbols": ["insert_order"] }));
    assert!(
        second.contains("returned earlier in this session") && !second.contains("def insert_order"),
        "{second}"
    );
    // Asked once more, the client evidently no longer has it: sent whole.
    let third = in_session("get_relevant_source", json!({ "symbols": ["insert_order"] }));
    assert!(third.contains("def insert_order(customer_id, total):"), "{third}");

    let (lines, _) = call(
        &mut server,
        5,
        "get_relevant_source",
        json!({ "file": "orders_api/routes.py", "start_line": 10, "end_line": 11 }),
    );
    assert!(
        lines.starts_with(
            "orders_api/routes.py:10-11\n```\n@router.post(\"\")\ndef create_order(payload: dict):\n```\n"
        ),
        "{lines}"
    );
    let (escape, err) = call(
        &mut server,
        6,
        "get_relevant_source",
        json!({ "file": "../graph.lbug" }),
    );
    // Refused, and said so in the answer; the rest of the call still answers.
    assert!(
        !err && escape.contains("must be a path inside the repository") && !escape.contains("graph.lbug\n```"),
        "{escape}"
    );

    let (impact, _) = call(
        &mut server,
        7,
        "analyze_change_impact",
        json!({ "target": "orders_api/routes.py" }),
    );
    assert!(
        impact.contains("web_gateway/src/ordersClient.ts [inferred 0.60]: createOrder")
            && impact.contains("## Tests to run"),
        "{impact}"
    );
    let (flow, _) = call(
        &mut server,
        8,
        "trace_execution_flow",
        json!({ "symbol": "POST /api/orders", "max_depth": 6 }),
    );
    assert!(
        flow.contains("createOrderHandler") && flow.contains("endpoint POST /orders") && flow.contains("create_order"),
        "{flow}"
    );
    let (deps, _) = call(
        &mut server,
        9,
        "find_dependencies",
        json!({ "target": "order.created" }),
    );
    assert!(deps.contains("PUBLISHES") && deps.contains("CONSUMES"), "{deps}");
    let (arch, _) = call(&mut server, 10, "get_architecture_context", json!({}));
    assert!(arch.contains("- notifier: depends on orders_api"), "{arch}");
    let (vague, err) = call(&mut server, 11, "trace_execution_flow", json!({ "symbol": "render" }));
    assert!(
        !err && vague.contains("names 2 things. Ask again with one qualified name"),
        "{vague}"
    );
    let (missing, err) = call(
        &mut server,
        12,
        "analyze_change_impact",
        json!({ "target": "no_such_symbol" }),
    );
    // Answered, not failed: the call tells what is missing.
    assert!(!err && missing.contains("is called `no_such_symbol`"), "{missing}");

    for text in [&pack, &again, &impact, &flow, &deps, &arch] {
        assert!(text.trim_end().lines().last().unwrap().starts_with("commit "), "{text}");
    }
}

#[test]
fn an_edited_file_is_reindexed_before_the_next_answer() {
    let (dir, mut server) = server();
    let (before, _) = call(
        &mut server,
        1,
        "search_code_context",
        json!({ "question": "cancel_order" }),
    );
    assert!(!before.contains("orders_api.routes.cancel_order"), "{before}");
    let file = dir.path().join("repo/orders_api/routes.py");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("\n\ndef cancel_order(order_id):\n    \"\"\"Cancel an order that was not shipped.\"\"\"\n    return find_order(order_id)\n");
    std::fs::write(&file, text).unwrap();
    let (after, _) = call(
        &mut server,
        2,
        "search_code_context",
        json!({ "question": "cancel_order" }),
    );
    assert!(
        after.contains("function orders_api.routes.cancel_order  def cancel_order(order_id)"),
        "{after}"
    );
    assert!(after.contains("Cancel an order that was not shipped."), "{after}");
}

#[test]
fn what_a_session_received_is_remembered_per_session_only() {
    let (_dir, mut server) = server();
    let ask = json!({ "symbols": ["insert_order"] });
    let a1 = server.call_in(Some("a"), "get_relevant_source", &ask).unwrap();
    assert!(a1.contains("def insert_order"), "{a1}");
    // Another session never received it: it gets the source.
    let b1 = server.call_in(Some("b"), "get_relevant_source", &ask).unwrap();
    assert!(b1.contains("def insert_order"), "{b1}");
    // One that nobody can say more of is never told it has something.
    for _ in 0..2 {
        let none = server.call_in(None, "get_relevant_source", &ask).unwrap();
        assert!(none.contains("def insert_order"), "{none}");
    }
    // The first session did receive it.
    let a2 = server.call_in(Some("a"), "get_relevant_source", &ask).unwrap();
    assert!(
        a2.contains("returned earlier") && !a2.contains("def insert_order"),
        "{a2}"
    );
}

#[test]
fn a_repeated_call_with_the_same_answer_gets_a_pointer_then_the_answer() {
    let (_dir, mut server) = server();
    let ask = json!({ "target": "insert_order" });
    let first = server.call_in(Some("s"), "find_dependencies", &ask).unwrap();
    assert!(first.contains("# Dependencies of"), "{first}");
    let second = server.call_in(Some("s"), "find_dependencies", &ask).unwrap();
    assert!(second.starts_with("Same answer as call 1 of this session"), "{second}");
    assert!(argus_retrieve::budget::count(&second) < 40, "{second}");
    let third = server.call_in(Some("s"), "find_dependencies", &ask).unwrap();
    assert_eq!(third, first);
}

#[test]
fn a_search_points_to_source_the_session_already_received() {
    let (_dir, mut server) = server();
    let ask = json!({ "question": "create_order must validate the payload" });
    let first = server.call_in(Some("s"), "search_code_context", &ask).unwrap();
    assert!(first.contains("def create_order(payload: dict):"), "{first}");
    let second = server.call_in(Some("s"), "search_code_context", &ask).unwrap();
    assert!(
        second.contains(argus_retrieve::SHOWN_EARLIER.trim_end())
            && !second.contains("def create_order(payload: dict):"),
        "{second}"
    );
    // Pointed to once: get_relevant_source now sends it whole.
    let source = server
        .call_in(
            Some("s"),
            "get_relevant_source",
            &json!({ "symbols": ["create_order"] }),
        )
        .unwrap();
    assert!(source.contains("def create_order(payload: dict):"), "{source}");
}

#[test]
fn source_calls_tolerate_absolute_paths_unknown_names_and_one_string() {
    let (_dir, mut server) = server();
    let abs = server.root().join("orders_api/routes.py");
    let (text, err) = call(
        &mut server,
        1,
        "get_relevant_source",
        json!({ "path": abs.display().to_string(), "line": 10, "end": 11 }),
    );
    assert!(
        !err && text.starts_with("orders_api/routes.py:10-11\n```\n@router.post"),
        "{text}"
    );
    // A path from another checkout: its tail is found under this root.
    let (text, err) = call(
        &mut server,
        2,
        "get_relevant_source",
        json!({ "file": "/elsewhere/other-checkout/orders_api/routes.py", "start_line": 10, "end_line": 9999 }),
    );
    assert!(!err && text.contains("orders_api/routes.py:10-"), "{text}");
    // One unknown name does not fail the known one; a single string is a list of one.
    let (text, err) = call(
        &mut server,
        3,
        "get_relevant_source",
        json!({ "symbols": ["no_such_thing_here", "create_order"] }),
    );
    assert!(!err, "{text}");
    assert!(
        text.contains("`no_such_thing_here`: no symbol of that name in the graph"),
        "{text}"
    );
    assert!(text.contains("def create_order(payload: dict):"), "{text}");
    let (text, err) = call(
        &mut server,
        4,
        "get_relevant_source",
        json!({ "symbols": "insert_order" }),
    );
    assert!(!err && text.contains("def insert_order"), "{text}");
    // A method by its class, as the other tools take it.
    for name in ["SmtpMailer.send", "SmtpMailer::send"] {
        let (text, err) = call(&mut server, 4, "get_relevant_source", json!({ "symbols": [name] }));
        assert!(
            !err && text.contains("SmtpMailer.send") && !text.contains("no symbol of that name"),
            "{name}: {text}"
        );
    }
    // A path outside the repository is still refused, as a line, not a failure of the call.
    let (text, _) = call(
        &mut server,
        5,
        "get_relevant_source",
        json!({ "file": "../../etc/passwd" }),
    );
    assert!(text.contains("must be a path inside the repository"), "{text}");
}

#[test]
fn a_file_outline_and_a_symbol_search_answer_without_reading_whole_files() {
    let (_dir, mut server) = server();
    let (text, err) = call(
        &mut server,
        1,
        "get_file_outline",
        json!({ "file": "orders_api/routes.py" }),
    );
    assert!(!err && text.starts_with("orders_api/routes.py: "), "{text}");
    assert!(text.contains("function orders_api.routes.create_order"), "{text}");
    let (text, err) = call(&mut server, 2, "search_symbols", json!({ "query": "insert_order" }));
    assert!(
        !err && text.contains("orders_api.repo.insert_order  orders_api/repo.py:13-20"),
        "{text}"
    );
    let (text, _) = call(&mut server, 3, "search_symbols", json!({ "query": "zzzz_nothing" }));
    assert!(text.starts_with("No symbol matches"), "{text}");
}

#[test]
fn impact_flow_and_dependencies_answer_an_unknown_name_and_take_absolute_paths() {
    let (_dir, mut server) = server();
    for tool in ["analyze_change_impact", "find_dependencies"] {
        let (text, err) = call(&mut server, 1, tool, json!({ "target": "no_such_symbol_anywhere" }));
        assert!(
            !err && text.contains("is called `no_such_symbol_anywhere`"),
            "{tool}: {text}"
        );
    }
    let (text, err) = call(
        &mut server,
        2,
        "trace_execution_flow",
        json!({ "symbol": "create_ordr" }),
    );
    assert!(!err && text.contains("is called `create_ordr`"), "{text}");
    // A file named by its absolute path, or from another checkout.
    let abs = server.root().join("orders_api/repo.py");
    let (text, err) = call(
        &mut server,
        3,
        "analyze_change_impact",
        json!({ "target": abs.display().to_string() }),
    );
    assert!(!err && text.starts_with("# Impact of changing"), "{text}");
    let (text, err) = call(
        &mut server,
        4,
        "find_dependencies",
        json!({ "target": "/tmp/worktrees/task-1/orders_api/repo.py" }),
    );
    assert!(!err && text.contains("# Dependencies of"), "{text}");
}

#[test]
fn files_named_from_a_sub_folder_or_by_name_alone_are_found_and_config_files_answered() {
    let (_dir, mut server) = server();
    let root = server.root().to_path_buf();
    // The agent works in a sub-folder and names files from there.
    server.set_cwd(Some(root.join("orders_api")));
    let (text, err) = call(&mut server, 1, "get_file_outline", json!({ "file": "routes.py" }));
    assert!(!err && text.starts_with("orders_api/routes.py: "), "{text}");
    // Without a working folder: the one file whose path ends with what was named.
    server.set_cwd(None);
    let (text, err) = call(
        &mut server,
        2,
        "get_file_outline",
        json!({ "file": "routes.py", "budget": 1400 }),
    );
    assert!(!err && text.starts_with("orders_api/routes.py: "), "{text}");
    let (text, err) = call(&mut server, 3, "analyze_change_impact", json!({ "target": "repo.py" }));
    assert!(!err && text.starts_with("# Impact of changing"), "{text}");
    // A file Argus does not parse as code: where it is named, not a failure.
    std::fs::create_dir_all(root.join("deploy")).unwrap();
    std::fs::write(
        root.join("deploy/compose.local.yaml"),
        "services:\n  api:\n    build: .\n",
    )
    .unwrap();
    std::fs::write(
        root.join("Makefile"),
        "up:\n\tdocker compose -f deploy/compose.local.yaml up\n",
    )
    .unwrap();
    let (text, err) = call(
        &mut server,
        4,
        "analyze_change_impact",
        json!({ "target": "compose.local.yaml" }),
    );
    assert!(!err, "{text}");
    // Indexed as a document or not parsed at all: either way, where its name appears.
    assert!(text.contains("compose.local.yaml` is named"), "{text}");
    assert!(
        text.contains("- Makefile:2: docker compose -f deploy/compose.local.yaml up"),
        "{text}"
    );
    std::fs::write(root.join("deploy/Dockerfile"), "FROM python:3.12\n").unwrap();
    std::fs::write(root.join("deploy/build.sh"), "docker build -f deploy/Dockerfile .\n").unwrap();
    let (text, err) = call(
        &mut server,
        6,
        "analyze_change_impact",
        json!({ "target": "deploy/Dockerfile" }),
    );
    assert!(
        !err && text.contains("- deploy/build.sh:1: docker build -f deploy/Dockerfile ."),
        "{text}"
    );
    // A name no file ends with.
    let (text, err) = call(
        &mut server,
        5,
        "get_file_outline",
        json!({ "file": "src/nowhere/at_all.py" }),
    );
    assert!(!err && text.contains("no file there ends with it"), "{text}");
}

#[test]
fn other_names_lists_and_envelopes_for_the_arguments_are_understood() {
    let (_dir, mut server) = server();
    let id = std::cell::Cell::new(0u64);
    let ask = |server: &mut Server, name: &str, args: Value| {
        id.set(id.get() + 1);
        call(server, id.get(), name, args)
    };
    // The one thing a tool needs, under the name another tool uses for it.
    for key in ["question", "query", "q", "text", "prompt", "task"] {
        let (text, err) = ask(
            &mut server,
            "search_code_context",
            json!({ key: "create_order", "budget": 700 + id.get() }),
        );
        assert!(!err && text.starts_with("# Context for: create_order"), "{key}: {text}");
    }
    for key in ["target", "file", "path", "file_path", "files"] {
        let (text, err) = ask(
            &mut server,
            "analyze_change_impact",
            json!({ key: "orders_api/repo.py", "budget": 900 + id.get() }),
        );
        assert!(!err && text.starts_with("# Impact of changing"), "{key}: {text}");
    }
    for key in ["symbol", "name", "targets", "symbols"] {
        for tool in ["analyze_change_impact", "find_dependencies"] {
            let (text, err) = ask(
                &mut server,
                tool,
                json!({ key: "create_order", "budget": 900 + id.get() }),
            );
            assert!(
                !err && (text.starts_with("# Impact of changing") || text.starts_with("# Dependencies of")),
                "{tool} {key}: {text}"
            );
        }
    }
    for key in ["symbol", "target", "name"] {
        let (text, err) = ask(
            &mut server,
            "trace_execution_flow",
            json!({ key: "orders_api.routes.create_order", "budget": 900 + id.get() }),
        );
        assert!(!err && text.starts_with("# Flow: "), "{key}: {text}");
    }
    for key in ["query", "question", "name", "symbol", "pattern"] {
        let (text, err) = ask(
            &mut server,
            "search_symbols",
            json!({ key: "create_order", "limit": 3 + id.get() % 5 }),
        );
        assert!(!err && text.contains("orders_api.routes.create_order"), "{key}: {text}");
        let (_, err) = ask(&mut server, "recall_memory", json!({ key: "orders" }));
        assert!(!err, "recall_memory {key}");
    }
    for key in ["file", "path", "file_path", "filename", "target"] {
        let (text, err) = ask(
            &mut server,
            "get_file_outline",
            json!({ key: "orders_api/routes.py", "budget": 900 + id.get() }),
        );
        assert!(!err && text.starts_with("orders_api/routes.py: "), "{key}: {text}");
    }

    // A list where one name is expected, names in one string, a number.
    let (text, err) = ask(
        &mut server,
        "analyze_change_impact",
        json!({ "target": ["create_order", "insert_order"] }),
    );
    assert!(
        !err && text.starts_with("# Impact of changing")
            && text.contains("create_order")
            && text.contains("insert_order"),
        "{text}"
    );
    let (text, err) = ask(
        &mut server,
        "analyze_change_impact",
        json!({ "target": "create_order, insert_order, no_such_name_x" }),
    );
    assert!(
        !err && text.starts_with("# Impact of changing") && text.contains("is called `no_such_name_x`"),
        "{text}"
    );
    let (text, err) = ask(
        &mut server,
        "analyze_change_impact",
        json!({ "target": "orders_api/routes.py orders_api/repo.py" }),
    );
    assert!(!err && text.starts_with("# Impact of changing"), "{text}");
    let (text, err) = ask(&mut server, "analyze_change_impact", json!({ "target": 123 }));
    assert!(!err && text.contains("is called `123`"), "{text}");
    let (text, err) = ask(
        &mut server,
        "search_code_context",
        json!({ "question": ["create_order", "payload"] }),
    );
    assert!(
        !err && text.starts_with("# Context for: create_order payload"),
        "{text}"
    );

    // Numbers in strings count; before, they were dropped without a word.
    let (text, err) = ask(&mut server, "search_symbols", json!({ "query": "order", "limit": "2" }));
    assert!(!err && text.lines().count() == 2, "{text}");
    let (small, _) = ask(
        &mut server,
        "search_code_context",
        json!({ "question": "create_order must validate the payload", "budget": "300" }),
    );
    assert!(argus_retrieve::budget::count(&small) <= 330, "{small}");

    // The arguments as a JSON string, wrapped once more, or one bare string.
    let raw = |server: &mut Server, params: Value| {
        let answers = exchange(
            server,
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params })],
        );
        let result = answers[0]["result"].clone();
        (
            result["content"][0]["text"].as_str().unwrap().to_string(),
            result["isError"].as_bool().unwrap(),
        )
    };
    for arguments in [
        json!("{\"target\":\"insert_order\",\"budget\":1111}"),
        json!({ "arguments": { "target": "insert_order", "budget": 1112 } }),
        json!({ "input": "{\"target\":\"insert_order\",\"budget\":1113}" }),
        json!("insert_order"),
        json!(["insert_order"]),
    ] {
        let (text, err) = raw(
            &mut server,
            json!({ "name": "analyze_change_impact", "arguments": arguments.clone() }),
        );
        assert!(!err && text.starts_with("# Impact of changing"), "{arguments}: {text}");
    }

    // The tool's name with the server's in front, or written another way.
    for (i, name) in [
        "local_graph.analyze_change_impact",
        "local_graph__analyze_change_impact",
        "mcp__local_graph__analyze_change_impact",
        "Analyze_Change_Impact",
        "analyze-change-impact",
    ]
    .into_iter()
    .enumerate()
    {
        let (text, err) = raw(
            &mut server,
            json!({ "name": name, "arguments": { "target": "find_order", "budget": 1200 + i } }),
        );
        assert!(!err && text.starts_with("# Impact of changing"), "{name}: {text}");
    }
    let (text, err) = raw(&mut server, json!({ "name": "local_graph.nope", "arguments": {} }));
    assert!(err && text.contains("the tools are: search_code_context"), "{text}");
}

#[test]
fn a_call_without_what_it_is_about_is_told_how_to_call_not_failed() {
    let (_dir, mut server) = server();
    let cases = [
        ("search_code_context", "question"),
        ("trace_execution_flow", "symbol"),
        ("analyze_change_impact", "target"),
        ("find_dependencies", "target"),
        ("get_relevant_source", "symbols"),
        ("get_file_outline", "file"),
        ("search_symbols", "query"),
        ("recall_memory", "query"),
        ("retain_memory", "text"),
    ];
    for (i, (tool, needs)) in cases.iter().enumerate() {
        let (text, err) = call(&mut server, i as u64, tool, json!({ "budget": 500, "service": "  " }));
        assert!(!err, "{tool}: {text}");
        assert!(
            text.contains(&format!("`{tool}` needs `{needs}`"))
                && text.contains("This call carried: budget: number, service: string")
                && text.contains("Call it like: {"),
            "{tool}: {text}"
        );
        // Told again in full, never "same answer as call N".
        let (again, _) = call(
            &mut server,
            100 + i as u64,
            tool,
            json!({ "budget": 500, "service": "  " }),
        );
        assert_eq!(again, text);
    }
    // Two strings that are not options: the server does not guess which one is meant.
    let (text, err) = call(
        &mut server,
        50,
        "analyze_change_impact",
        json!({ "a": "create_order", "b": "find_order" }),
    );
    assert!(
        !err && text.contains("needs `target`") && text.contains("a: string, b: string"),
        "{text}"
    );
    // One string under a name of the caller's own is the target.
    let (text, err) = call(
        &mut server,
        51,
        "analyze_change_impact",
        json!({ "thing": "create_order", "budget": 900 }),
    );
    assert!(!err && text.starts_with("# Impact of changing"), "{text}");
}

#[test]
fn names_written_the_way_a_model_writes_them_are_found() {
    let (_dir, mut server) = server();
    let root = server.root().to_path_buf();
    let mut id = 0;
    for target in [
        "create_order()",
        "`create_order`",
        "def create_order(payload: dict):",
        "orders_api/routes.py::create_order",
        "orders_api/routes.py#create_order",
        "routes.py::create_order",
    ] {
        id += 1;
        let (text, err) = call(&mut server, id, "analyze_change_impact", json!({ "target": target }));
        assert!(
            !err && text.starts_with("# Impact of changing") && text.contains("create_order"),
            "{target}: {text}"
        );
        assert!(
            !text.contains("find_order  "),
            "{target}: only the symbol named: {text}"
        );
    }
    // The end of a qualified name: `module.function`, `Type::method`.
    for target in [
        "routes.create_order",
        "AuditLog.recordDelivery",
        "AuditLog::recordDelivery()",
    ] {
        id += 1;
        let (text, err) = call(&mut server, id, "find_dependencies", json!({ "target": target }));
        assert!(!err && text.starts_with("# Dependencies of"), "{target}: {text}");
    }
    for target in [
        "orders_api/routes.py:12",
        "orders_api/routes.py:10-20",
        "orders_api/routes.py#L10",
        "file:orders_api/routes.py",
        "orders_api\\routes.py",
        "orders_api//routes.py",
        "orders_api/./routes.py",
        "./orders_api/routes.py",
        "\"orders_api/routes.py\"",
        "orders_api/",
        "orders_api",
    ] {
        id += 1;
        for tool in ["analyze_change_impact", "find_dependencies"] {
            let (text, err) = call(&mut server, id, tool, json!({ "target": target }));
            assert!(
                !err && (text.starts_with("# Impact of changing") || text.starts_with("# Dependencies of")),
                "{tool} {target}: {text}"
            );
        }
    }
    let (text, err) = call(
        &mut server,
        90,
        "get_file_outline",
        json!({ "file": "orders_api/routes.py:12" }),
    );
    assert!(!err && text.starts_with("orders_api/routes.py: "), "{text}");
    // A line range after the path, or as `lines`, is the range that is read.
    let (text, err) = call(
        &mut server,
        91,
        "get_relevant_source",
        json!({ "file": "orders_api/routes.py:3-5" }),
    );
    assert!(!err && text.starts_with("orders_api/routes.py:3-5\n"), "{text}");
    let (text, err) = call(
        &mut server,
        92,
        "get_relevant_source",
        json!({ "file": "orders_api/routes.py", "lines": "4-6" }),
    );
    assert!(!err && text.starts_with("orders_api/routes.py:4-6\n"), "{text}");

    // A file name that several files have: which ones, instead of "nothing is called".
    for dir in ["deploy/one", "deploy/two"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(root.join(dir).join("Dockerfile"), "FROM python:3.12\n").unwrap();
    }
    for tool in ["analyze_change_impact", "find_dependencies", "trace_execution_flow"] {
        let (text, err) = call(
            &mut server,
            93,
            tool,
            json!({ "target": "Dockerfile", "symbol": "Dockerfile" }),
        );
        assert!(
            !err && text.contains("matches 2 files: ") && text.contains("deploy/one/Dockerfile"),
            "{tool}: {text}"
        );
    }
}

#[test]
fn a_flow_from_a_service_and_other_words_for_the_direction_are_answered() {
    let (_dir, mut server) = server();
    let (text, err) = call(&mut server, 1, "trace_execution_flow", json!({ "symbol": "notifier" }));
    assert!(
        !err && (text.contains("`notifier` is a service of the graph") && text.contains("find_dependencies")),
        "a service is answered, not failed: {text}"
    );
    let (down, _) = call(
        &mut server,
        2,
        "trace_execution_flow",
        json!({ "symbol": "orders_api.repo.insert_order" }),
    );
    let (up, _) = call(
        &mut server,
        3,
        "trace_execution_flow",
        json!({ "symbol": "orders_api.repo.insert_order", "direction": "upstream" }),
    );
    assert_ne!(down, up);
    for word in ["up", "callers", "incoming", "Upstream", "reverse"] {
        let (text, err) = call(
            &mut server,
            4,
            "trace_execution_flow",
            json!({ "symbol": "orders_api.repo.insert_order", "direction": word, "max_depth": "4" }),
        );
        assert!(!err, "{text}");
        assert_eq!(text.lines().next(), up.lines().next(), "{word} is upstream");
    }
    for word in ["down", "callees", "forward"] {
        let (text, _) = call(
            &mut server,
            5,
            "trace_execution_flow",
            json!({ "symbol": "orders_api.repo.insert_order", "direction": word, "depth": 4 }),
        );
        assert_eq!(text.lines().next(), down.lines().next(), "{word} is downstream");
    }
    let (both, err) = call(
        &mut server,
        6,
        "trace_execution_flow",
        json!({ "symbol": "orders_api.repo.insert_order", "direction": "both" }),
    );
    assert!(
        !err && both.contains(up.lines().next().unwrap()) && both.contains(down.lines().next().unwrap()),
        "{both}"
    );
}

#[test]
fn a_service_the_graph_does_not_have_is_said_and_the_whole_graph_answers() {
    let (_dir, mut server) = server();
    let (text, err) = call(
        &mut server,
        1,
        "search_code_context",
        json!({ "question": "create_order", "service": "backend" }),
    );
    assert!(
        !err && text.starts_with("note: no service is called `backend` (services: "),
        "{text}"
    );
    assert!(text.contains("orders_api") && text.contains("## Start here"), "{text}");
    let (text, err) = call(
        &mut server,
        2,
        "get_architecture_context",
        json!({ "service": "backend" }),
    );
    assert!(
        !err && text.starts_with("note: no service is called `backend`") && text.contains("# Architecture"),
        "{text}"
    );
    // Another spelling of a service that exists is that service.
    let (text, err) = call(
        &mut server,
        3,
        "search_code_context",
        json!({ "question": "create_order", "service": "work/Orders_API/" }),
    );
    assert!(!err && text.starts_with("# Context for: create_order"), "{text}");
}

#[test]
fn a_long_question_is_cut_for_the_search_and_not_sent_back() {
    let (_dir, mut server) = server();
    let mut question = String::from("create_order must validate the payload before it is stored. ");
    for i in 0..400 {
        question.push_str(&format!(
            "paragraph{i} of a pasted page that names nothing in the code; "
        ));
    }
    let started = std::time::Instant::now();
    let (text, err) = call(&mut server, 1, "search_code_context", json!({ "question": question }));
    assert!(
        !err && text.contains("## Start here") && text.contains("create_order"),
        "{text}"
    );
    assert!(
        text.starts_with(&format!(
            "note: the question has {} characters; its first 1500 were searched.",
            question.trim().chars().count()
        )),
        "{text}"
    );
    assert!(
        !text.contains("paragraph9 "),
        "the question is not sent back whole: {text}"
    );
    assert!(
        text.len() < question.len() / 2,
        "{} bytes for a question of {}",
        text.len(),
        question.len()
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );
    // Odd characters are words to search, never a query error.
    for odd in [
        "\"create_order\" AND (payload OR *) NOT -x",
        "MATCH (n) DETACH DELETE n; //",
        "a:b/c\\d `e` 'f' {g} [h] \u{0} 訂單 заказ",
    ] {
        let (text, err) = call(&mut server, 2, "search_code_context", json!({ "question": odd }));
        assert!(!err && text.starts_with("# Context for: "), "{odd}: {text}");
        let (text, err) = call(&mut server, 3, "analyze_change_impact", json!({ "target": odd }));
        assert!(!err, "{odd}: {text}");
    }
}

#[test]
fn a_slow_refresh_runs_beside_the_call_which_answers_from_the_graph_as_it_is() {
    let (dir, mut server) = server();
    let (before, _) = call(&mut server, 1, "search_symbols", json!({ "query": "quibble_zephyr" }));
    assert!(before.starts_with("No symbol matches"), "{before}");
    // No time at all is allowed for the refresh: the call answers at once.
    server.refresh_wait = Some(Duration::ZERO);
    let file = dir.path().join("repo/orders_api/routes.py");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("\n\ndef quibble_zephyr(order_id):\n    return find_order(order_id)\n");
    std::fs::write(&file, text).unwrap();
    let (first, err) = call(&mut server, 2, "search_symbols", json!({ "query": "quibble_zephyr" }));
    assert!(!err, "{first}");
    if !first.contains("orders_api.routes.quibble_zephyr") {
        assert!(
            first.starts_with("note: the index is being brought up to date in the background")
                || first.starts_with("note: the graph is being rebuilt after a change to the code"),
            "an answer from the graph as it was says so: {first}"
        );
    }
    // The refresh goes on by itself; a call that may wait for it has the
    // new symbol and no note.
    server.refresh_wait = Some(Duration::from_secs(120));
    let (text, err) = call(&mut server, 3, "search_symbols", json!({ "query": "quibble_zephyr" }));
    assert!(
        !err && text.starts_with("function orders_api.routes.quibble_zephyr"),
        "{text}"
    );
    assert!(!server.refreshing());
}

#[test]
fn a_client_on_stdio_gets_every_answer_whole() {
    let (_dir, mut server) = server();
    for (tool, args, code) in [
        (
            "analyze_change_impact",
            json!({ "target": "insert_order" }),
            "# Impact of changing",
        ),
        (
            "get_relevant_source",
            json!({ "symbols": ["insert_order"] }),
            "def insert_order",
        ),
        (
            "search_code_context",
            json!({ "question": "create_order must validate the payload" }),
            "def create_order",
        ),
    ] {
        let (first, _) = call(&mut server, 1, tool, args.clone());
        assert!(first.contains(code), "{tool}: {first}");
        assert_eq!(call(&mut server, 2, tool, args).0, first, "{tool}");
    }
}

#[test]
fn a_call_says_which_codex_thread_it_comes_from() {
    let of = |params: Value| {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
        argus_mcp::thread(&message).map(str::to_string)
    };
    let meta = json!({ "callId": "c1", "threadId": "thread-1", "windowId": "thread-1:2" });
    assert_eq!(
        of(json!({ "name": "search_symbols", "_meta": meta })),
        Some("thread-1".to_string())
    );
    for other in [
        json!({ "name": "search_symbols" }),
        json!({ "_meta": { "progressToken": 3 } }),
        json!({ "_meta": { "threadId": 7 } }),
        json!({ "_meta": "thread-1" }),
        Value::Null,
        // From a script: what it prints of the answer nobody knows.
        json!({ "_meta": { "callId": "exec-0f8b0a52-7d0e-4c62-9f5e-1c1f6a7e2b11", "threadId": "thread-1" } }),
    ] {
        assert_eq!(of(other.clone()), None, "{other}");
    }
}

#[test]
fn a_call_says_where_the_conversation_it_comes_from_works() {
    let call = |workspaces: Value| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "search_symbols", "_meta": {
            "callId": "exec-0f8b0a52-7d0e-4c62-9f5e-1c1f6a7e2b11",
            "threadId": "thread-1",
            "x-codex-turn-metadata": { "turn_id": "t1", "workspaces": workspaces },
        } } })
    };
    let one = call(json!({ "/work/shop": { "has_changes": true } }));
    assert_eq!(argus_mcp::workspace(&one), Some("/work/shop"));
    // Also from a script, whose answer nobody can point to.
    assert_eq!(
        (argus_mcp::asking_thread(&one), argus_mcp::thread(&one)),
        (Some("thread-1"), None)
    );
    // None, or which of them nobody can tell.
    for workspaces in [json!({}), json!({ "/work/shop": {}, "/work/billing": {} }), Value::Null] {
        assert_eq!(argus_mcp::workspace(&call(workspaces.clone())), None, "{workspaces}");
    }
    assert_eq!(
        argus_mcp::workspace(&json!({ "method": "tools/call", "params": {} })),
        None
    );
}

#[test]
fn the_list_of_files_is_not_read_from_disk_for_every_call() {
    let (_dir, mut server) = server();
    let root = server.root().to_path_buf();
    server.listing_for = Duration::from_secs(600);
    std::fs::write(root.join("Makefile"), "up:\n\tdocker compose -f compose.dev.yaml up\n").unwrap();
    std::fs::write(root.join("compose.dev.yaml"), "services: {}\n").unwrap();
    let (text, _) = call(
        &mut server,
        1,
        "analyze_change_impact",
        json!({ "target": "compose.dev.yaml" }),
    );
    assert!(
        text.contains("- Makefile:2: docker compose -f compose.dev.yaml up"),
        "{text}"
    );
    // A file made after the list was read is still found by its name: a name
    // that is not in the list is looked for on disk again.
    std::fs::create_dir_all(root.join("deploy")).unwrap();
    std::fs::write(root.join("deploy/later.toml"), "x = 1\n").unwrap();
    let (text, err) = call(&mut server, 2, "get_file_outline", json!({ "file": "later.toml" }));
    assert!(!err && text.starts_with("deploy/later.toml: "), "{text}");
}

#[test]
fn optional_methods_and_a_client_s_own_responses_are_answered_or_ignored() {
    let (_dir, mut server) = server();
    let answers = exchange(
        &mut server,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/templates/list" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "logging/setLevel", "params": { "level": "info" } }),
            json!({ "jsonrpc": "2.0", "id": 9, "result": {} }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "prompts/list" }),
        ],
    );
    assert_eq!(answers.len(), 3, "{answers:?}");
    assert_eq!(answers[0]["result"]["resourceTemplates"], json!([]));
    assert_eq!(answers[1]["result"], json!({}));
    assert_eq!(answers[2]["id"], 3);
    // A client that checks arguments against the schema lets extra ones through.
    for t in tools() {
        assert!(t.input_schema.get("additionalProperties").is_none(), "{}", t.name);
    }
}

#[test]
fn only_an_argument_that_says_it_is_the_fact_is_stored() {
    let (_dir, mut server) = server();
    // Arguments meant for recall_memory, one bare string, another tool's
    // argument: each is told how to call, and nothing is stored.
    for args in [
        json!({ "query": "what did we decide about token expiry" }),
        json!("where are orders created"),
        json!({ "question": "is the cart cleared after checkout?", "kind": "decision" }),
        json!(["tokens", "expire"]),
    ] {
        let (text, err) = call(&mut server, 1, "retain_memory", args.clone());
        assert!(
            !err && text.contains("`retain_memory` needs `text`") && text.contains("Nothing was looked up"),
            "{args}: {text}"
        );
        assert!(!text.contains("stored;"), "{args}: {text}");
    }
    let (text, _) = call(
        &mut server,
        2,
        "recall_memory",
        json!({ "query": "token expiry cart orders" }),
    );
    assert!(!text.contains("[world]") && !text.contains("[decision]"), "{text}");
    for word in ["token expiry", "orders created", "cart cleared"] {
        assert!(!text.contains(word), "{word} was stored: {text}");
    }
    // A longer name that only ends in the tool's name is not the write tool.
    let (text, err) = call(
        &mut server,
        3,
        "xx_retain_memory",
        json!({ "text": "Carts are cleared after checkout." }),
    );
    assert!(err && text.contains("unknown tool"), "{text}");
    assert_eq!(argus_mcp::tool_name("xx_retain_memory"), "xx_retain_memory");
    assert_eq!(argus_mcp::tool_name("xx_search_symbols"), "search_symbols");
    // Its own name, also with the server's name in front, and the names a
    // fact goes by, store.
    let (text, err) = call(
        &mut server,
        4,
        "local_graph.retain_memory",
        json!({ "text": "Tokens expire after 15 minutes.", "kind": "decision" }),
    );
    assert!(!err && text.starts_with("stored"), "{text}");
    let (text, err) = call(
        &mut server,
        5,
        "mcp__local_graph__retain_memory",
        json!({ "fact": "Carts are cleared after checkout." }),
    );
    assert!(!err && text.starts_with("stored"), "{text}");
    let (text, _) = call(&mut server, 6, "recall_memory", json!({ "query": "token expiry" }));
    assert!(text.contains("Tokens expire after 15 minutes."), "{text}");
}

#[test]
fn a_folder_with_more_files_than_are_read_says_so_in_the_first_line() {
    let (dir, mut server) = server();
    let pkg = dir.path().join("repo/bulk/pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    for i in 1..=40 {
        std::fs::write(
            pkg.join(format!("n{i}.py")),
            format!("def bulk_fn_{i}():\n    return {i}\n"),
        )
        .unwrap();
    }
    for (tool, id) in [("analyze_change_impact", 1), ("find_dependencies", 2)] {
        let (text, err) = call(&mut server, id, tool, json!({ "target": "bulk/pkg" }));
        assert!(
            !err && text.starts_with(
                "note: `bulk/pkg` holds 40 indexed files; only the first 30 (by path, up to bulk/pkg/n36.py) were taken"
            ),
            "{tool}: {text}"
        );
        assert!(text.contains("NOT for the whole folder"), "{tool}: {text}");
    }
    // A folder that is read whole has no such line.
    let small = dir.path().join("repo/bulk/few");
    std::fs::create_dir_all(&small).unwrap();
    for i in 1..=3 {
        std::fs::write(
            small.join(format!("m{i}.py")),
            format!("def few_fn_{i}():\n    return {i}\n"),
        )
        .unwrap();
    }
    let (text, err) = call(&mut server, 3, "analyze_change_impact", json!({ "target": "bulk/few" }));
    assert!(!err && text.starts_with("# Impact of changing"), "{text}");
    assert!(!text.contains("note:"), "{text}");
}

#[test]
fn the_part_in_front_of_a_name_is_never_dropped_without_a_word() {
    let (dir, mut server) = server();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("ledger")).unwrap();
    std::fs::write(
        root.join("ledger/models.py"),
        "class Entry:\n    def persist_row(self):\n        return 1\n\n\ndef lone_helper_fn():\n    return Entry().persist_row()\n",
    )
    .unwrap();
    std::fs::write(
        root.join("ledger/basket.py"),
        "class Basket:\n    def persist_row(self):\n        return 2\n",
    )
    .unwrap();
    // `Type#name`: that type's method only (both were taken before).
    let (text, err) = call(
        &mut server,
        1,
        "analyze_change_impact",
        json!({ "target": "Entry#persist_row" }),
    );
    let head = text.lines().next().unwrap_or("");
    assert!(
        !err && head.starts_with("# Impact of changing") && head.contains("Entry.persist_row"),
        "{text}"
    );
    assert!(!head.contains("Basket"), "{text}");
    // A file that does not exist in front of a name several things have:
    // which they are, not the impact of all of them.
    let (text, err) = call(
        &mut server,
        2,
        "analyze_change_impact",
        json!({ "target": "nofile.py::persist_row" }),
    );
    assert!(!err && !text.contains("# Impact of changing"), "{text}");
    assert!(
        text.contains("is called `nofile.py`") && text.contains("`persist_row` alone names 2 things"),
        "{text}"
    );
    assert!(
        text.contains("Entry.persist_row") && text.contains("Basket.persist_row"),
        "{text}"
    );
    // In front of a name only one thing has: answered, with a line that says so.
    let (text, err) = call(
        &mut server,
        3,
        "analyze_change_impact",
        json!({ "target": "nofile.py::lone_helper_fn" }),
    );
    assert!(
        !err && text.starts_with("note: nothing in the graph is called `nofile.py`; `lone_helper_fn` is taken as "),
        "{text}"
    );
    assert!(text.contains("# Impact of changing"), "{text}");
    // A file that has no such symbol: the whole file, said.
    let (text, err) = call(
        &mut server,
        4,
        "analyze_change_impact",
        json!({ "target": "ledger/models.py::no_such_thing" }),
    );
    assert!(
        !err && text.starts_with(
            "note: `ledger/models.py` has no symbol called `no_such_thing`; this is answered for the whole file."
        ),
        "{text}"
    );
    // The file's own symbol is found as before, with no note.
    let (text, err) = call(
        &mut server,
        5,
        "analyze_change_impact",
        json!({ "target": "ledger/basket.py::persist_row" }),
    );
    let head = text.lines().next().unwrap_or("");
    assert!(
        !err && head.starts_with("# Impact of changing")
            && head.contains("Basket.persist_row")
            && !head.contains("Entry"),
        "{text}"
    );
}

#[test]
fn a_graph_that_is_being_rebuilt_gives_no_answer_made_of_edges() {
    let (_dir, mut server) = server();
    let (whole, _) = call(
        &mut server,
        1,
        "analyze_change_impact",
        json!({ "target": "insert_order" }),
    );
    assert!(whole.starts_with("# Impact of changing"), "{whole}");
    // The refresh beside the calls has taken a changed file out of the graph
    // and not stored the edges again yet (no check of its own in between).
    server.keep_fresh = false;
    server.set_rebuilding(true);
    assert!(server.rebuilding());
    for (tool, args) in [
        ("analyze_change_impact", json!({ "target": "insert_order" })),
        ("find_dependencies", json!({ "target": "insert_order" })),
        (
            "trace_execution_flow",
            json!({ "symbol": "insert_order", "direction": "upstream" }),
        ),
    ] {
        let (text, err) = call(&mut server, 2, tool, args);
        assert!(
            !err && text.starts_with("The graph is being rebuilt after a change to the code.")
                && text.contains("Ask again in a few seconds"),
            "{tool}: {text}"
        );
        assert!(
            !text.contains("symbol(s) affected") && !text.contains("# Impact") && !text.contains("commit"),
            "{tool}: {text}"
        );
    }
    // The other tools answer, and say what can be missing.
    let (text, err) = call(&mut server, 3, "search_symbols", json!({ "query": "insert_order" }));
    assert!(
        !err && text.starts_with("note: the graph is being rebuilt after a change to the code")
            && text.contains("insert_order"),
        "{text}"
    );
    let (text, err) = call(
        &mut server,
        4,
        "search_code_context",
        json!({ "question": "insert_order" }),
    );
    assert!(
        !err && text.starts_with("note: the graph is being rebuilt") && text.contains("# Context for: "),
        "{text}"
    );
    // Done: the answer is whole again, not a pointer to the notice.
    server.set_rebuilding(false);
    let (text, _) = call(
        &mut server,
        5,
        "analyze_change_impact",
        json!({ "target": "insert_order" }),
    );
    assert!(text.starts_with("# Impact of changing"), "{text}");
    let (text, _) = call(&mut server, 6, "search_symbols", json!({ "query": "insert_order" }));
    assert!(!text.contains("note:"), "{text}");
}

#[test]
fn a_table_can_be_traced_and_its_impact_names_who_writes_it() {
    let (_dir, mut server) = server();
    let (flow, err) = call(
        &mut server,
        1,
        "trace_execution_flow",
        json!({ "symbol": "orders", "direction": "downstream" }),
    );
    assert!(!err, "{flow}");
    assert!(
        flow.starts_with("note: `orders` is a table, where a flow ends; this is what leads to it.\n# Flow: what leads to table orders\n"),
        "{flow}"
    );
    assert!(flow.contains("insert_order") && flow.contains("create_order"), "{flow}");
    let (down, _) = call(
        &mut server,
        2,
        "trace_execution_flow",
        json!({ "symbol": "insert_order" }),
    );
    assert!(down.contains("table orders at 17"), "{down}");

    let (impact, _) = call(&mut server, 3, "analyze_change_impact", json!({ "target": "orders" }));
    assert!(
        impact.contains("orders_api/repo.py: find_order 23-27 at 26, insert_order 13-20 at 17"),
        "the reader and the writer: {impact}"
    );
    // A module and a service of one name: both, the service first.
    let (deps, _) = call(&mut server, 4, "find_dependencies", json!({ "target": "orders_api" }));
    assert!(deps.contains("DEPENDS_ON"), "{deps}");
    // A call that only shares the name is counted with its place.
    let (render, _) = call(
        &mut server,
        5,
        "analyze_change_impact",
        json!({ "target": "notifier/src/templates.ts::render", "why": "render" }),
    );
    assert!(
        render.contains("1 more call(s) name `render` and their target is not known: notifier/src/consumer.ts:20"),
        "{render}"
    );
    // The chain of a far result, for who asks for it.
    let (why, _) = call(
        &mut server,
        6,
        "analyze_change_impact",
        json!({ "target": "insert_order", "why": "createOrder" }),
    );
    assert!(why.contains("## How createOrder is reached (3 steps)"), "{why}");
}

/// Questions of a person are answered beside the tools, from the same graph.
#[test]
fn a_reader_answers_without_the_server() {
    let (dir, mut server) = server();
    exchange(
        &mut server,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "deps", "arguments": { "target": "create_order" } } }),
        ],
    );
    let headline = |server: &mut Server| {
        let until = Instant::now() + Duration::from_secs(30);
        let answer = server.reader(until).ask("who calls insert_order", None).unwrap();
        serde_json::to_value(&answer).unwrap()["headline"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(headline(&mut server), "`insert_order` has 1 caller: `create_order`.");
    // A file that changed is read before the answer.
    std::fs::write(
        dir.path().join("repo/orders_api/extra.py"),
        "from .repo import insert_order\n\n\ndef again():\n    return insert_order(1, 2)\n",
    )
    .unwrap();
    assert_eq!(
        headline(&mut server),
        "`insert_order` has 2 callers: `again` and `create_order`."
    );
}

/// A graph that changed files are written into is not whole. The question
/// waits for it, and what was read meanwhile is never the answer.
#[test]
fn a_reader_waits_until_the_graph_is_whole() {
    let (_dir, mut server) = server();
    server.reader(Instant::now() + Duration::from_secs(60));
    // No refresh of its own from here on, which would end the one that is played.
    server.keep_fresh = false;
    let reader = server.reader(Instant::now() + Duration::from_millis(100));
    server.set_rebuilding(true);
    let answer = reader.ask("who calls insert_order", None).unwrap();
    assert!(answer.is_none(), "{answer:?}");

    let reader = server.reader(Instant::now() + Duration::from_secs(60));
    let asked = std::thread::spawn(move || reader.ask("who calls insert_order", None).unwrap());
    std::thread::sleep(Duration::from_millis(100));
    assert!(!asked.is_finished(), "it waits");
    server.set_rebuilding(false);
    let answer = serde_json::to_value(asked.join().unwrap()).unwrap();
    assert_eq!(answer["headline"], "`insert_order` has 1 caller: `create_order`.");
}
