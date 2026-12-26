//! The values of configuration files are in no pack and in no answer, and the bodies that an older
//! Argus stored show none either.
use argus_retrieve::ask::{ask, render_answer, AskOptions};
use argus_retrieve::{evidence_pack, index_repo, IndexOptions, PackOptions, ABOUT_NOT_SHOWN, NOT_SHOWN};
use argus_store::{GraphStore, Store};
use std::path::PathBuf;

const SETTINGS: &str = "src/application.yml";
const YAML: &str = "server:\n  port: 8080\nspring:\n  datasource:\n    username: ${DB_USER}\n    password: hunter2\npayments:\n  provider: hunter2\n  retries: 3\n";

/// In two parts, so that no one takes this file for a leak.
fn key() -> String {
    ["sk_", "live_9hK2mVt9LpW4cZb48XsQ7xR2"].concat()
}

fn shop() -> (tempfile::TempDir, PathBuf, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join(SETTINGS), YAML).unwrap();
    let code = format!(
        "def charge(cents, key=\"{0}\"):\n    return pay(\"{0}\", cents)\n\n\ndef pay(key, cents):\n    return cents\n",
        key()
    );
    std::fs::write(root.join("src/pay.py"), code).unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, root, store)
}

fn pack(store: &Store, task: &str) -> String {
    let options = PackOptions {
        budget: 6000,
        ..PackOptions::default()
    };
    evidence_pack(store, task, &options).unwrap().text
}

/// Everything the graph keeps of a file as text.
fn stored(store: &Store, path: &str) -> String {
    let symbols = store.symbols_in_file(path).unwrap();
    let texts = symbols.iter().map(|s| {
        let body = store.symbol_body(&s.id).unwrap().unwrap_or_default();
        format!("{} {} {} {}\n{body}\n", s.name, s.qualified_name, s.signature, s.doc)
    });
    texts.collect()
}

#[test]
fn a_pack_shows_the_keys_of_the_settings_and_says_once_that_values_are_left_out() {
    let (_dir, _root, store) = shop();
    let text = pack(&store, "change the datasource password and payments in application.yml");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(
        text.contains(&format!("    username: ${{DB_USER}}\n    password: {NOT_SHOWN}\n")),
        "{text}"
    );
    assert!(text.contains("  port: 8080\n"), "{text}");
    assert_eq!(text.matches(ABOUT_NOT_SHOWN).count(), 1, "{text}");
}

#[test]
fn a_pack_without_such_a_source_says_nothing_about_values() {
    let (_dir, _root, store) = shop();
    let text = pack(&store, "pay must round the cents");
    assert!(text.contains("def pay(key, cents):"), "{text}");
    assert!(!text.contains(&key()), "{text}");
    let shows_charge = text.contains(NOT_SHOWN);
    assert_eq!(text.contains(ABOUT_NOT_SHOWN), shows_charge, "{text}");
}

#[test]
fn the_measured_section_of_a_pack_shows_no_key_either() {
    let (_dir, _root, store) = shop();
    let measured = format!(
        "## Measured\n`charge` 80%\n```\n    return pay(\"{}\", cents)\n```",
        key()
    );
    let options = PackOptions {
        budget: 6000,
        measured: Some(measured),
        ..PackOptions::default()
    };
    let text = evidence_pack(&store, "charge is slow", &options).unwrap().text;
    assert!(
        text.contains(&format!("    return pay(\"{NOT_SHOWN}\", cents)")),
        "{text}"
    );
    assert!(!text.contains(&key()), "{text}");
}

#[test]
fn an_answer_shows_no_key_that_is_written_in_code() {
    let (_dir, root, store) = shop();
    let options = AskOptions {
        root: Some(root),
        time: std::time::Duration::from_secs(60),
        ..AskOptions::default()
    };
    for question in [
        "what is charge",
        "who calls pay",
        "where is charge",
        "what does charge call",
    ] {
        let answer = ask(&store, question, &options).unwrap();
        let text = render_answer(&answer);
        assert!(!text.contains(&key()[8..]), "{question}: {text}");
    }
}

/// The bodies of a graph that an older Argus made have the values in them. They are not shown,
/// and the first run with other rules reads every file again.
#[test]
fn the_bodies_of_an_older_graph_show_no_value_and_go_with_the_next_rules() {
    let (_dir, root, store) = shop();
    let hash = argus_core::content_hash(YAML.as_bytes());
    let mut older = argus_index::parse_file(SETTINGS, "shop", YAML.as_bytes(), &hash)
        .unwrap()
        .unwrap();
    let lines: Vec<&str> = YAML.lines().collect();
    for symbol in older.symbols.iter_mut().filter(|s| !s.body.is_empty()) {
        symbol.body = lines[symbol.start_line as usize - 1..symbol.end_line as usize].join("\n");
    }
    store.insert_parsed(&older, "", 0).unwrap();
    assert!(stored(&store, SETTINGS).contains("hunter2"));

    let task = "change the datasource password and payments in application.yml";
    assert!(!pack(&store, task).contains("hunter2"));
    // Without its file the pack shows what is stored.
    std::fs::remove_file(root.join(SETTINGS)).unwrap();
    let text = pack(&store, task);
    assert!(
        !text.contains("hunter2") && text.contains(&format!("password: {NOT_SHOWN}")),
        "{text}"
    );

    std::fs::write(root.join(SETTINGS), YAML).unwrap();
    store.delete_records("graph", "").unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    let text = stored(&store, SETTINGS);
    assert!(!text.contains("hunter2") && text.contains(NOT_SHOWN), "{text}");
}
