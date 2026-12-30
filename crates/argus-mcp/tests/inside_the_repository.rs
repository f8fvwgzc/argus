//! The graph tools read for programs that are shut out of the rest of the disk. They read no
//! file that lies outside of the repository, whatever link in it leads there, and none that by
//! its name holds passwords or keys.
#![cfg(unix)]
use argus_mcp::{tools, Server};
use argus_retrieve::{index_repo, IndexOptions};
use argus_store::Store;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::Duration;

/// Stands in every file outside of the repository, and in one inside that is not opened.
const PRIVATE: &str = "KingfisherNest";

struct Home {
    dir: tempfile::TempDir,
    root: PathBuf,
}

/// A home folder with files of its owner, and a repository in it.
fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(dir.path().join("private")).unwrap();
    let mine = format!("export function own{PRIVATE}() {{\n  return 'the {PRIVATE} of the owner';\n}}\n");
    fs::write(dir.path().join("private/mine.ts"), &mine).unwrap();
    fs::write(
        dir.path().join("private/plan.txt"),
        format!("cartTotal and {PRIVATE}\n"),
    )
    .unwrap();
    fs::write(
        root.join("src/cart.ts"),
        "export function cartTotal() {\n  return 1;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/pay.ts"),
        "import { cartTotal } from './cart';\nexport const pay = () => cartTotal();\n",
    )
    .unwrap();
    Home { dir, root }
}

fn server(home: &Home, looks_again: bool) -> Server {
    let store = Store::open(&home.dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &home.root, &IndexOptions::default()).unwrap();
    let mut server = Server::new(Box::new(store), &home.root, IndexOptions::default());
    server.fresh_for = if looks_again {
        Duration::ZERO
    } else {
        Duration::from_secs(3600)
    };
    server.listing_for = Duration::ZERO;
    server
}

fn call(server: &mut Server, name: &str, args: Value) -> String {
    let message =
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
    let mut out = Vec::new();
    server.serve(format!("{message}\n").as_bytes(), &mut out).unwrap();
    let answer: Value = serde_json::from_slice(&out).unwrap();
    answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Asks every tool about every name in every way it takes one, and looks for what is private.
fn ask_all(server: &mut Server, names: &[&str]) {
    for tool in tools() {
        let tool = tool.name;
        for name in names {
            for args in [
                json!({ "file": name }),
                json!({ "file": name, "start_line": 1, "end_line": 400 }),
                json!({ "symbols": [name] }),
                json!({ "symbol": name }),
                json!({ "target": name }),
                json!({ "query": name }),
                json!({ "from": name, "to": "cartTotal" }),
            ] {
                let answer = call(server, tool, args.clone());
                assert!(!answer.contains(&format!("the {PRIVATE}")), "{tool} {args}: {answer}");
                assert!(!answer.contains(&format!("and {PRIVATE}")), "{tool} {args}: {answer}");
            }
        }
    }
}

#[test]
fn what_a_link_leads_to_outside_of_the_repository_is_shown_by_no_tool() {
    let home = home();
    let private = home.dir.path().join("private");
    symlink("../../private/mine.ts", home.root.join("src/linked.ts")).unwrap();
    symlink(private.join("mine.ts"), home.root.join("src/whole.ts")).unwrap();
    symlink(private.join("plan.txt"), home.root.join("plan.txt")).unwrap();
    symlink(&private, home.root.join("src/far")).unwrap();
    // One inside is a file of the repository like any other.
    symlink("cart.ts", home.root.join("src/same.ts")).unwrap();
    let mut server = server(&home, true);
    let whole = |path: &str| home.root.join(path).to_string_lossy().into_owned();
    let (linked, plan) = (whole("src/linked.ts"), whole("plan.txt"));
    let own = format!("own{PRIVATE}");
    ask_all(
        &mut server,
        &[
            "src/linked.ts",
            "src/whole.ts",
            "plan.txt",
            "src/far/mine.ts",
            "src/far/plan.txt",
            "src/far",
            &linked,
            &plan,
            &own,
            "cartTotal",
        ],
    );
    let source = |server: &mut Server, file: &str| call(server, "get_relevant_source", json!({ "file": file }));
    assert!(source(&mut server, "src/linked.ts").contains("is not a file in"));
    assert!(source(&mut server, "plan.txt").contains("is not a file in"));
    assert!(source(&mut server, "src/same.ts").contains("export function cartTotal"));
}

/// The graph still has the file as it was, and the file is a link now.
#[test]
fn a_file_that_became_a_link_out_of_the_repository_is_not_read() {
    for looks_again in [false, true] {
        let home = home();
        let mut server = server(&home, looks_again);
        fs::remove_file(home.root.join("src/cart.ts")).unwrap();
        symlink("../../private/mine.ts", home.root.join("src/cart.ts")).unwrap();
        ask_all(&mut server, &["src/cart.ts", "cartTotal", "src/pay.ts", "src"]);
        let answer = call(&mut server, "get_relevant_source", json!({ "file": "src/cart.ts" }));
        assert!(!answer.contains("```"), "{answer}");
    }
}

#[test]
fn a_file_that_holds_passwords_or_keys_by_its_name_is_not_opened() {
    let home = home();
    fs::write(
        home.root.join(".env"),
        format!("NOTE=x\n# the {PRIVATE} of cartTotal\n"),
    )
    .unwrap();
    fs::write(home.root.join("deploy.pem"), format!("the {PRIVATE} and cartTotal\n")).unwrap();
    fs::write(home.root.join(".env.example"), "# cartTotal goes here\nNOTE=\n").unwrap();
    let mut server = server(&home, true);
    server.set_for_others(true);
    ask_all(&mut server, &[".env", "deploy.pem", "cartTotal", "NOTE"]);
    for tool in ["get_relevant_source", "get_file_outline"] {
        for file in [".env", "deploy.pem"] {
            let answer = call(&mut server, tool, json!({ "file": file }));
            let refused =
                format!("{file}: a file with this name often holds passwords or keys, so Argus does not open it.\n");
            assert!(
                answer.starts_with(&refused) && !answer.contains("```"),
                "{tool}: {answer}"
            );
        }
    }
    // The pattern for one has no value in it.
    let example = call(&mut server, "get_relevant_source", json!({ "file": ".env.example" }));
    assert!(example.contains("cartTotal goes here"), "{example}");
}

/// A setting can be the only user of a function: whoever changes it has to know.
#[test]
fn a_file_with_passwords_that_names_a_function_is_no_reason_to_say_that_nothing_does() {
    let home = home();
    fs::write(
        home.root.join("src/report.ts"),
        "export function sendWeeklyReport() {\n  return 1;\n}\n",
    )
    .unwrap();
    fs::write(
        home.root.join(".env"),
        format!("# which job runs\nJOB_HANDLER=sendWeeklyReport\nDB_PASSWORD={PRIVATE}\n"),
    )
    .unwrap();
    let mut server = server(&home, true);
    let ask = json!({ "target": "sendWeeklyReport" });
    let own = call(&mut server, "analyze_change_impact", ask.clone());
    assert!(
        own.contains(
            "The graph knows no user of `sendWeeklyReport`, but 1 other line(s) have its name:\n\
             - .env:2: JOB_HANDLER=<value not shown>\n"
        ),
        "{own}"
    );
    assert!(!own.contains(PRIVATE), "{own}");
    // What an agent of a workspace is told goes to its team.
    server.set_for_others(true);
    let others = call(&mut server, "analyze_change_impact", ask);
    assert!(
        others.contains("The graph knows no user of `sendWeeklyReport`, and no other line of the code has its name.\n"),
        "{others}"
    );
    assert!(!others.contains(".env"), "{others}");
}
