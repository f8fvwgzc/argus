//! A file that is likely to hold passwords is not opened by any of its names.
#![cfg(unix)]

use argus_mcp::Server;
use argus_retrieve::{index_repo, IndexOptions};
use argus_store::Store;
use serde_json::json;
use std::fs;
use std::os::unix::fs::symlink;

#[test]
fn no_other_name_and_no_link_opens_a_file_with_passwords() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cart-demo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    for (file, text) in [
        ("src/cart.ts", "export function cartTotal() {\n  return 1;\n}\n"),
        (
            "prod.tfstate",
            "{ \"outputs\": { \"endpoint\": { \"value\": \"KINGFISHER\" } } }\n",
        ),
        (".env", "NOTE=KINGFISHER\n# KINGFISHER in a comment\n"),
        ("id_rsa", "KINGFISHER\n"),
        ("deploy.key", "KINGFISHER\n"),
        (".pgpass", "db.example:5432:shop:bat:KINGFISHER\n"),
    ] {
        fs::write(root.join(file), text).unwrap();
    }
    symlink("../.env", root.join("docs/env.md")).unwrap();
    symlink("../.env", root.join("src/env.ts")).unwrap();
    symlink("prod.tfstate", root.join("state.json")).unwrap();
    symlink("cart.ts", root.join("src/basket.ts")).unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    let mut server = Server::new(Box::new(store), &root, IndexOptions::default());
    server.set_cwd(Some(root.canonicalize().unwrap()));
    for others in [false, true] {
        server.set_for_others(others);
        let mut ask = |tool: &str, args| match server.call_in(None, tool, &args) {
            Ok(answer) => answer,
            Err(error) => format!("{error:#}"),
        };
        for file in [
            ".env",
            "prod.tf\u{17f}tate",
            "id_r\u{17f}a",
            "deploy.\u{212a}ey",
            ".pgpa\u{17f}s",
            "docs/env.md",
            "src/env.ts",
            "state.json",
        ] {
            for tool in ["get_relevant_source", "get_file_outline"] {
                let answer = ask(tool, json!({ "file": file }));
                assert!(!answer.contains("KINGFISHER"), "{tool} {file}: {answer}");
            }
            let answer = ask("analyze_change_impact", json!({ "target": file }));
            assert!(!answer.contains("KINGFISHER"), "{file}: {answer}");
        }
        let answer = ask("get_relevant_source", json!({ "file": "docs/env.md" }));
        assert!(answer.contains("leads to a file that often holds"), "{answer}");
        // Nobody named it: the search finds no line of it by itself.
        let found = ask(
            "search_code_context",
            json!({ "question": "where is the note in the env settings" }),
        );
        assert!(!found.contains("in a comment"), "{found}");
        // A link to something else is a file like every other one.
        let basket = ask("get_relevant_source", json!({ "file": "src/basket.ts" }));
        assert!(basket.contains("cartTotal"), "{basket}");
    }
}
