//! A database whose process was stopped before it wrote its log back, and
//! full-text indexes that lost rows because of it.
//!
//! LadybugDB takes the rows of the log back in on the next open, but not
//! their entries in a full-text index. Such a row is not found by a search,
//! and once a newer row is indexed, deleting it fails for good.

mod common;

use argus_core::{kind, lang, method, AppRecord, EdgeType, NodeLabel, NodeRec, ParsedFile, Resolved};
use argus_store::{GraphStore, Store};
use common::{edge, file, open, placeholder, sym, COMMIT, NOW};
use std::path::PathBuf;
use tempfile::TempDir;

const A: &str = "orders_api/a.py";
const B: &str = "orders_api/b.py";
const C: &str = "orders_api/c.py";

fn parsed(path: &str, names: &[&str]) -> ParsedFile {
    let f = file(path, "orders_api", lang::PYTHON);
    let symbols = names
        .iter()
        .enumerate()
        .map(|(i, n)| sym(&f, n, kind::FUNCTION, 1 + 10 * i as i64, 5 + 10 * i as i64))
        .collect();
    ParsedFile {
        file: Some(f),
        symbols,
        ..ParsedFile::default()
    }
}

fn write(store: &Store, path: &str, names: &[&str]) {
    store.insert_parsed(&parsed(path, names), COMMIT, NOW).unwrap();
}

fn db(dir: &TempDir) -> PathBuf {
    dir.path().join("graph.lbug")
}

/// The files of an open store as a killed process leaves them.
fn killed(dir: &TempDir) -> TempDir {
    let copy = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(dir.path()).unwrap().flatten() {
        std::fs::copy(entry.path(), copy.path().join(entry.file_name())).unwrap();
    }
    assert!(log(&copy).is_file(), "the kill left a log");
    copy
}

fn note(id: &str) -> AppRecord {
    AppRecord {
        kind: "note".into(),
        id: id.into(),
        owner: "shop".into(),
        seq: 1,
        updated_at: NOW,
        data: format!("{{\"text\":\"{}\"}}", "word ".repeat(400)),
    }
}

fn log(dir: &TempDir) -> PathBuf {
    dir.path().join("graph.lbug.wal")
}

fn found(store: &Store, text: &str) -> Vec<String> {
    store.search(text, 10).unwrap().into_iter().map(|h| h.name).collect()
}

/// A store with two files, the second written after the last checkpoint,
/// whose process was killed. `None` without the fts extension.
fn killed_store() -> Option<TempDir> {
    let (dir, store) = open();
    if !store.fts_enabled() {
        return None;
    }
    write(&store, A, &["create_order"]);
    assert!(store.checkpoint().unwrap());
    write(&store, B, &["cancel_order"]);
    Some(killed(&dir))
}

/// The database of [`killed_store`] as an older version left it: opened
/// again, the log written back, the index without the rows of the log.
/// `state`: whether the database says its indexes are whole.
fn broken_store(state: bool) -> Option<TempDir> {
    let dir = killed_store()?;
    let old = lbug::Database::new(db(&dir), lbug::SystemConfig::default()).unwrap();
    let conn = lbug::Connection::new(&old).unwrap();
    let run = |q: &str| conn.query(q).map(|r| r.to_string()).unwrap();
    if !state {
        run("MATCH (m:Meta {key:'fts_indexes'}) DELETE m;");
    }
    run("CHECKPOINT;");
    drop(conn);
    drop(old);
    assert!(!log(&dir).exists(), "nothing says that the index lost rows");
    Some(dir)
}

#[test]
fn rows_written_right_before_a_kill_are_found_and_can_be_deleted() {
    let Some(dir) = killed_store() else { return };
    let store = Store::open(&db(&dir)).unwrap();
    assert!(found(&store, "cancel order").contains(&"cancel_order".to_string()));
    // A newer row is indexed, then the file written before the kill changes.
    write(&store, C, &["refund_order"]);
    store.delete_file(B).unwrap();
    assert!(!found(&store, "cancel order").contains(&"cancel_order".to_string()));
    write(&store, B, &["cancel_whole_order"]);
    assert!(found(&store, "cancel order").contains(&"cancel_whole_order".to_string()));
}

/// A kill in the middle of a write leaves a log whose end is not whole.
#[test]
fn a_log_that_ends_in_the_middle_of_a_write_loses_only_that_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_without_fts(&db(&dir)).unwrap();
    assert_eq!(store.damaged_log(), None);
    store.put_records(&[note("first")]).unwrap();
    let first = std::fs::metadata(log(&dir)).unwrap().len();
    store.put_records(&[note("second")]).unwrap();
    let both = std::fs::metadata(log(&dir)).unwrap().len();
    assert!(first < both, "a write makes the log longer");
    let ids = |store: &Store| -> Vec<String> {
        let found = store.list_records("note", "", i64::MIN).unwrap();
        found.into_iter().map(|r| r.id).collect()
    };
    // The last eight bytes of a record are its checksum.
    let places = [first + 1, first + 60, (first + both) / 2, both - 8, both - 1];
    let is_whole = std::fs::read(log(&dir)).unwrap();
    let cut = places.map(|at| is_whole[..at as usize].to_vec());
    // A file system can give a file its length before it writes the bytes.
    let empty = places.map(|at| {
        let mut bytes = is_whole.clone();
        bytes[at as usize..].fill(0);
        bytes
    });
    for (case, found) in cut.into_iter().chain(empty).enumerate() {
        let copy = killed(&dir);
        std::fs::write(log(&copy), &found).unwrap();
        let store = Store::open_without_fts(&db(&copy)).unwrap();
        assert_eq!(ids(&store), ["first"], "case {case}, {first} to {both}");
        if let Some(kept) = store.damaged_log() {
            assert_eq!(std::fs::read(kept).unwrap(), found, "the log as it was found");
        }
        store.put_records(&[note("third")]).unwrap();
        drop(store);
        let store = Store::open_without_fts(&db(&copy)).unwrap();
        assert_eq!(ids(&store), ["first", "third"]);
        assert_eq!(store.damaged_log(), None, "it is repaired");
    }
    // Something else than a kill: bytes in the middle are wrong.
    let copy = killed(&dir);
    let mut bytes = std::fs::read(log(&copy)).unwrap();
    let middle = (first + both) as usize / 2;
    bytes[middle] ^= 0xFF;
    std::fs::write(log(&copy), &bytes).unwrap();
    let store = Store::open_without_fts(&db(&copy)).unwrap();
    assert_eq!(ids(&store), ["first"]);
    assert_eq!(std::fs::read(store.damaged_log().unwrap()).unwrap(), bytes);
}

/// What is wrong is said, and nobody is sent to look for another process.
#[test]
fn only_a_database_that_another_has_open_is_called_in_use() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(db(&dir), "this is no database").unwrap();
    let Err(error) = Store::open_without_fts(&db(&dir)) else {
        panic!("it is no database")
    };
    assert!(!argus_store::is_in_use(&error), "{error:#}");
    assert!(argus_store::is_in_use(
        &anyhow::anyhow!("Could not set lock on file : graph.lbug").context("cannot open it")
    ));
}

#[test]
fn a_graph_an_older_version_left_broken_is_repaired_when_it_is_opened() {
    let Some(dir) = broken_store(false) else { return };
    let store = Store::open(&db(&dir)).unwrap();
    assert!(found(&store, "cancel order").contains(&"cancel_order".to_string()));
    write(&store, C, &["refund_order"]);
    store.delete_files(&[A.to_string(), B.to_string()]).unwrap();
    assert_eq!(found(&store, "order"), ["refund_order"]);
}

#[test]
fn an_index_that_lost_rows_is_built_again_by_the_write_that_meets_it() {
    // Nothing says that rows are missing: only the write finds out.
    let Some(dir) = broken_store(true) else { return };
    let store = Store::open(&db(&dir)).unwrap();
    write(&store, C, &["refund_order"]);
    store.delete_file(B).unwrap();
    assert_eq!(found(&store, "cancel order"), ["create_order", "refund_order"]);
    write(&store, B, &["cancel_order"]);
    assert_eq!(found(&store, "cancel order")[0], "cancel_order");
}

#[test]
fn a_kill_without_the_extension_is_remembered_until_it_is_there() {
    let Some(dir) = killed_store() else { return };
    drop(Store::open_without_fts(&db(&dir)).unwrap());
    assert!(!log(&dir).exists(), "the log was written back without the index");
    let store = Store::open(&db(&dir)).unwrap();
    assert!(found(&store, "cancel order").contains(&"cancel_order".to_string()));
}

#[test]
fn an_open_that_writes_nothing_and_a_checkpoint_leave_no_log() {
    let (dir, store) = open();
    write(&store, A, &["create_order"]);
    assert!(store.checkpoint().unwrap());
    assert!(!log(&dir).exists(), "after a checkpoint");
    drop(store);
    let store = Store::open(&db(&dir)).unwrap();
    assert!(!log(&dir).exists(), "after an open that changed nothing");
    assert_eq!(store.file_hashes().unwrap().len(), 1);
}

/// Where the rows of the placeholder Symbols are in their table.
fn placeholder_rows(store: &Store) -> String {
    store
        .raw("MATCH (s:Symbol) WHERE s.kind = 'unresolved' RETURN s.name, offset(id(s)) ORDER BY s.name;")
        .unwrap()
}

#[test]
fn placeholders_that_stay_keep_their_row() {
    let (_dir, store) = open();
    write(&store, A, &["create_order", "price_order"]);
    let callers: Vec<String> = store.symbols_in_file(A).unwrap().into_iter().map(|n| n.id).collect();
    let resolved = |names: &[&str]| Resolved {
        nodes: names.iter().map(|n| placeholder(n)).collect(),
        edges: names
            .iter()
            .map(|n| {
                let to = placeholder(n).id;
                edge(&callers[0], &to, EdgeType::Calls, 0.0, method::UNRESOLVED, A, 2, 2)
            })
            .collect(),
        ..Resolved::default()
    };
    store
        .replace_edges(&resolved(&["charge", "notify"]), COMMIT, NOW)
        .unwrap();
    let before = placeholder_rows(&store);
    store
        .replace_edges(&resolved(&["charge", "notify"]), COMMIT, NOW)
        .unwrap();
    assert_eq!(placeholder_rows(&store), before, "the same names: the same rows");
    // One goes, one comes, one stays.
    store
        .replace_edges(&resolved(&["notify", "audit"]), COMMIT, NOW)
        .unwrap();
    let after = placeholder_rows(&store);
    let row = |all: &str, name: &str| all.lines().find(|l| l.starts_with(name)).map(str::to_string);
    assert_eq!(row(&after, "notify"), row(&before, "notify"));
    assert!(
        row(&after, "audit").is_some() && row(&after, "charge").is_none(),
        "{after}"
    );
    assert_eq!(store.unresolved_out(&callers[0]).unwrap(), 2);
    // The same name with other contents is written anew.
    let mut other = resolved(&["notify"]);
    other.nodes[0].doc = "sent by mail".to_string();
    store.replace_edges(&other, COMMIT, NOW).unwrap();
    let notify: Vec<NodeRec> = store.nodes(&[placeholder("notify").id]).unwrap();
    assert_eq!((notify.len(), notify[0].doc.as_str()), (1, "sent by mail"));
}

#[test]
fn many_files_are_deleted_at_once_like_one_by_one() {
    let (_one, one) = open();
    let (_all, all) = open();
    let files: Vec<ParsedFile> = (0..450)
        .map(|i| {
            let service = if i % 3 == 0 { "billing" } else { "orders_api" };
            let f = file(&format!("{service}/f{i}.py"), service, lang::PYTHON);
            let symbols = vec![sym(&f, &format!("handle_{i}"), kind::FUNCTION, 1, 5)];
            ParsedFile {
                file: Some(f),
                symbols,
                ..ParsedFile::default()
            }
        })
        .collect();
    let mut gone: Vec<String> = files
        .iter()
        .map(|f| f.file.as_ref().unwrap().path.clone())
        .filter(|p| p.starts_with("billing/") || p.ends_with("7.py"))
        .collect();
    // A path that is named twice, and one that is not indexed.
    gone.push(gone[0].clone());
    gone.push("never/indexed.py".to_string());
    for store in [&one, &all] {
        store.insert_parsed_bulk(&files, COMMIT, NOW).unwrap();
    }
    for path in &gone {
        one.delete_file(path).unwrap();
    }
    all.delete_files(&gone).unwrap();
    let state = |s: &Store| {
        let mut paths: Vec<String> = s.file_hashes().unwrap().into_keys().collect();
        paths.sort();
        let names = |label| -> Vec<String> {
            let mut names: Vec<String> = s
                .nodes_by_label(label, 1000)
                .unwrap()
                .into_iter()
                .map(|n| n.name)
                .collect();
            names.sort();
            names
        };
        (
            paths,
            names(NodeLabel::Symbol),
            names(NodeLabel::Service),
            s.stats().unwrap(),
        )
    };
    assert_eq!(state(&all), state(&one));
    assert_eq!(state(&all).2, ["orders_api"], "a service without files goes too");
}
