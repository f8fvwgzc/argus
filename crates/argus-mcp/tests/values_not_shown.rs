//! No tool gives Codex the value of a setting: not of a file that is in the graph, and not of one
//! that is only on disk.
use argus_mcp::{tools, Server};
use argus_retrieve::{index_repo, IndexOptions, ABOUT_NOT_SHOWN, NOT_SHOWN};
use argus_store::Store;
use serde_json::{json, Value};
use std::time::Duration;

const FILES: &[(&str, &str)] = &[
    (
        "src/application.yml",
        "server:\n  port: 8080\nspring:\n  datasource:\n    password: hunter2\n",
    ),
    (
        "compose.yaml",
        "services:\n  db:\n    environment:\n      - DB_PASSWORD=hunter2\n    env_file: shop.env\n",
    ),
    (
        "shop.env",
        "PORT=8080\nDB_PASSWORD=hunter2\n# DB_PASSWORD=hunter2 before\n",
    ),
    ("shop.properties", "shop.port=8080\nshop.password=hunter2\n"),
    (
        "Dockerfile",
        "FROM node:22\nCOPY shop.env /etc/hunter/shop.env\nENV API_TOKEN=hunter2 FILE=shop.env\n",
    ),
    ("src/shop.py", "def datasource():\n    return open('shop.env')\n"),
];

fn server() -> (tempfile::TempDir, Server) {
    server_of(FILES)
}

fn server_of(files: &[(&str, &str)]) -> (tempfile::TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    std::fs::create_dir_all(root.join("src")).unwrap();
    for (path, text) in files {
        std::fs::write(root.join(path), text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    let mut server = Server::new(Box::new(store), &root, IndexOptions::default());
    server.fresh_for = Duration::ZERO;
    server.listing_for = Duration::ZERO;
    (dir, server)
}

fn call(server: &mut Server, name: &str, args: Value) -> String {
    let message =
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
    let mut out = Vec::new();
    server.serve(format!("{message}\n").as_bytes(), &mut out).unwrap();
    let answer: Value = serde_json::from_slice(&out).unwrap();
    answer["result"]["content"][0]["text"].as_str().unwrap().to_string()
}

#[test]
fn no_tool_shows_the_value_of_a_setting() {
    let (_dir, mut server) = server();
    let words = [
        "datasource password",
        "password",
        "hunter2",
        "DB_PASSWORD",
        "shop.env",
        "application.yml",
    ];
    let named = FILES.iter().map(|(path, _)| *path).chain(words);
    for name in named.collect::<Vec<_>>() {
        for tool in tools() {
            let tool = tool.name;
            if tool == "retain_memory" {
                continue;
            }
            // Each tool takes what it knows of these.
            let args = json!({ "query": name, "target": name, "file": name, "symbols": [name], "from": name, "to": "shop.py" });
            let text = call(&mut server, tool, args);
            assert!(
                !text.replace(&format!("`{name}`"), "").contains("hunter2") || name == "hunter2",
                "{tool} {name}: {text}"
            );
        }
    }
}

#[test]
fn lines_of_a_file_show_its_keys_and_that_values_are_left_out() {
    let (_dir, mut server) = server();
    for (path, text) in FILES {
        let shown = call(
            &mut server,
            "get_relevant_source",
            json!({ "file": path, "start_line": 1, "end_line": 9 }),
        );
        assert!(!shown.contains("hunter2"), "{shown}");
        assert_eq!(
            shown.matches(ABOUT_NOT_SHOWN).count(),
            usize::from(text.contains("hunter2")),
            "{shown}"
        );
    }
    let one = call(
        &mut server,
        "get_relevant_source",
        json!({ "file": "shop.env", "start_line": 2, "end_line": 2 }),
    );
    assert!(
        one.starts_with(&format!("shop.env:2-2\n```\nDB_PASSWORD={NOT_SHOWN}\n```\n")),
        "{one}"
    );
    // In the middle of a list the line alone does not say what it is a value of.
    let symbol = call(&mut server, "get_relevant_source", json!({ "symbols": ["spring"] }));
    assert!(symbol.contains(&format!("    password: {NOT_SHOWN}\n")), "{symbol}");
}

#[test]
fn every_answer_with_such_a_line_says_once_what_it_means() {
    let (_dir, mut server) = server_of(&[
        ("shop.env", "PORT=8080\n"),
        ("Dockerfile", "FROM node:22\nENV API_TOKEN=hunter2 FILE=shop.env\n"),
        (
            "src/names.py",
            "ADMIN_PASSWORD = \"hunter2\"\nDB_PASSWORD = \"hunter2\"\n",
        ),
    ]);
    // Above the line with the commit, where an answer has one.
    let commit = "commit (not a git repository)\n";
    for (tool, args, last) in [
        ("get_file_outline", json!({ "file": "src/names.py" }), commit),
        (
            "search_code_context",
            json!({ "query": "rename `ADMIN_PASSWORD`" }),
            commit,
        ),
        ("find_dependencies", json!({ "target": "shop.env" }), ""),
    ] {
        let text = call(&mut server, tool, args);
        assert!(text.contains(NOT_SHOWN) && !text.contains("hunter2"), "{tool}: {text}");
        assert_eq!(text.matches(ABOUT_NOT_SHOWN).count(), 1, "{tool}: {text}");
        assert!(
            text.ends_with(&format!("\n{ABOUT_NOT_SHOWN}\n{last}")),
            "{tool}: {text}"
        );
    }
    // Nothing is missing here.
    let text = call(&mut server, "get_file_outline", json!({ "file": "shop.env" }));
    assert!(!text.contains(ABOUT_NOT_SHOWN), "{text}");
}

#[test]
fn a_line_that_names_a_file_is_shown_without_its_value() {
    let (_dir, mut server) = server();
    let text = call(&mut server, "find_dependencies", json!({ "target": "shop.env" }));
    assert!(text.contains("- compose.yaml:5: env_file: shop.env\n"), "{text}");
    assert!(
        text.contains(&format!("- Dockerfile:3: ENV API_TOKEN={NOT_SHOWN} FILE=shop.env\n")),
        "{text}"
    );
    assert!(text.contains("- src/shop.py:2: return open('shop.env')\n"), "{text}");
}
