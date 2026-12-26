//! A database whose process was stopped before it wrote its log back, and
//! full-text indexes that lost rows because of it.
//!
//! LadybugDB takes the rows of the log back in on the next open, but not
//! their entries in a full-text index. Such a row is not found by a search,
//! and once a newer row is indexed, deleting it fails for good.

mod common;

use argus_core::{
    kind, lang, method, AppRecord, Direction, EdgeType, MemoryRec, NodeLabel, NodeRec, ParsedFile, Resolved,
};
use argus_store::{GraphStore, Store};
use common::{edge, file, open, placeholder, sorted, sym, COMMIT, NOW};
use std::os::unix::fs::PermissionsExt;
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

fn remember(store: &Store, text: &str) {
    let fact = MemoryRec {
        id: text.into(),
        text: text.into(),
        created_at: NOW,
        valid_at: NOW,
        ..MemoryRec::default()
    };
    store.put_memory(&fact).unwrap();
}

/// The remembered facts that a search for `text` finds, in the order of the alphabet.
fn remembered(store: &Store, text: &str) -> Vec<String> {
    let found = store.search_memories(text, 10, false).unwrap();
    let mut texts: Vec<String> = found.into_iter().map(|(fact, _)| fact.text).collect();
    texts.sort();
    texts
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

/// An index that is made over a row takes a word in up to its zero byte, and looks for another
/// one when the row goes: the row could never be deleted again.
#[test]
fn a_zero_byte_in_a_text_is_stored_as_a_space() {
    let (_dir, store) = open();
    let mut a = parsed(A, &["create_order"]);
    a.symbols[0].signature = "def create_order(separator=\"either\0\")".to_string();
    store.insert_parsed(&a, COMMIT, NOW).unwrap();
    remember(&store, "Ship\0on Monday");
    let stored = store.symbols_in_file(A).unwrap().remove(0);
    assert_eq!(stored.signature, "def create_order(separator=\"either \")");
    assert_eq!(remembered(&store, "monday"), ["Ship on Monday"]);
    // Both rows can be changed.
    remember(&store, "Ship\0on Monday");
    write(&store, A, &["cancel_order"]);
    assert_eq!(found(&store, "order"), ["cancel_order"]);
}

#[test]
fn a_row_with_a_zero_byte_that_an_older_version_stored_can_be_deleted() {
    let (dir, store) = open();
    if !store.fts_enabled() {
        return;
    }
    write(&store, A, &["create_order"]);
    remember(&store, "Ship on Monday");
    drop(store);
    let older = lbug::Database::new(db(&dir), lbug::SystemConfig::default()).unwrap();
    let conn = lbug::Connection::new(&older).unwrap();
    conn.query("LOAD fts;").unwrap();
    // The rows are written before their index is made, as in a first run.
    for (table, index, column) in [("Symbol", "sym_fts", "doc"), ("Memory", "mem_fts", "text")] {
        conn.query(&format!("CALL DROP_FTS_INDEX('{table}', '{index}');"))
            .unwrap();
        let mut write = conn
            .prepare(&format!("MATCH (n:{table}) SET n.{column} = $text;"))
            .unwrap();
        let text = lbug::Value::String("(separator = \"either\0\")".to_string());
        conn.execute(&mut write, vec![("text", text)]).unwrap();
        let columns = if table == "Symbol" {
            "'name', 'qualified_name', 'signature', 'doc', 'search_text'"
        } else {
            "'text', 'key', 'tags_text', 'signals'"
        };
        conn.query(&format!("CALL CREATE_FTS_INDEX('{table}', '{index}', [{columns}]);"))
            .unwrap();
    }
    drop(conn);
    drop(older);
    let store = Store::open(&db(&dir)).unwrap();
    store.delete_file(A).unwrap();
    assert!(found(&store, "order").is_empty());
    write(&store, A, &["cancel_order"]);
    assert_eq!(found(&store, "order"), ["cancel_order"]);
    let to = dir.path().join("copy.lbug");
    assert!(store.copy_code(&to, "graph", NOW).unwrap(), "a copy forgets the facts");
    assert!(remembered(&Store::open(&to).unwrap(), "either").is_empty());
}

#[test]
fn a_kill_without_the_extension_is_remembered_until_it_is_there() {
    let Some(dir) = killed_store() else { return };
    drop(Store::open_without_fts(&db(&dir)).unwrap());
    assert!(!log(&dir).exists(), "the log was written back without the index");
    let store = Store::open(&db(&dir)).unwrap();
    assert!(found(&store, "cancel order").contains(&"cancel_order".to_string()));
}

/// Hands over the folder of an open database that has just made the index of its facts
/// and has not written its log back. Does nothing without the fts extension.
fn with_an_index_in_the_log(look: impl FnOnce(&TempDir)) {
    let (dir, store) = open();
    if !store.fts_enabled() {
        return;
    }
    write(&store, A, &["create_order"]);
    remember(&store, "Ship on Monday");
    drop(store);
    let database = lbug::Database::new(db(&dir), lbug::SystemConfig::default().auto_checkpoint(false)).unwrap();
    let conn = lbug::Connection::new(&database).unwrap();
    conn.query("LOAD fts;").unwrap();
    conn.query("CALL DROP_FTS_INDEX('Memory', 'mem_fts');").unwrap();
    // A checkpoint begins with a new file, and there can be none in a folder that is only
    // read. The making of the index needs one file too, which is therefore there.
    std::fs::write(dir.path().join("graph.lbug.shadow"), "").unwrap();
    let folder = |mode| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
    folder(0o555);
    let made = conn.query("CALL CREATE_FTS_INDEX('Memory', 'mem_fts', ['text', 'key', 'tags_text', 'signals']);");
    folder(0o755);
    let error = made.expect_err("the checkpoint that follows the index fails");
    assert!(error.to_string().contains("post-commit checkpoint failed"), "{error}");
    look(&dir);
}

/// LadybugDB ends the process that opens a database whose log holds a full-text index.
#[test]
fn a_database_killed_right_after_an_index_was_made_opens_again_with_all_its_rows() {
    with_an_index_in_the_log(|dir| {
        let dir = killed(dir);
        let store = Store::open(&db(&dir)).unwrap();
        assert_eq!(store.damaged_log(), None, "nothing is lost");
        assert_eq!(found(&store, "create order"), ["create_order"]);
        assert_eq!(remembered(&store, "monday"), ["Ship on Monday"]);
        // The indexes are whole: rows can be added and deleted.
        remember(&store, "Test on Sunday");
        write(&store, A, &["cancel_order"]);
        assert_eq!(found(&store, "order"), ["cancel_order"]);
        drop(store);
        let store = Store::open(&db(&dir)).unwrap();
        assert_eq!(remembered(&store, "ship test"), ["Ship on Monday", "Test on Sunday"]);
    });
}

const PATH_TO_OPEN: &str = "ARGUS_TEST_LOG_OF_ANOTHER";

/// Not a test of its own: the second process of the one below.
#[test]
fn another_process() {
    if let Some(path) = std::env::var_os(PATH_TO_OPEN) {
        let error = Store::open(&PathBuf::from(path)).expect_err("the first process holds the file");
        assert!(argus_store::is_in_use(&error), "{error:#}");
    }
}

#[test]
fn the_log_of_a_database_that_another_process_has_open_is_left_alone() {
    with_an_index_in_the_log(|dir| {
        let before = std::fs::read(log(dir)).unwrap();
        let mut other = std::process::Command::new(std::env::current_exe().unwrap());
        let run = other.args(["--exact", "another_process"]).env(PATH_TO_OPEN, db(dir));
        assert!(run.output().unwrap().status.success());
        assert_eq!(std::fs::read(log(dir)).unwrap(), before);
    });
}

/// A process that is killed while an index is made or dropped leaves tables of it, and no index.
#[test]
fn an_index_is_made_over_what_a_stopped_one_left_behind() {
    let (dir, store) = open();
    if !store.fts_enabled() {
        return;
    }
    write(&store, A, &["create_order"]);
    drop(store);
    let raw = lbug::Database::new(db(&dir), lbug::SystemConfig::default()).unwrap();
    let conn = lbug::Connection::new(&raw).unwrap();
    for statement in [
        "LOAD fts;",
        "CALL enable_internal_catalog=true;",
        "CALL _DROP_FTS_INDEX('Symbol', 'sym_fts');",
        "CHECKPOINT;",
    ] {
        conn.query(statement).unwrap();
    }
    drop(conn);
    drop(raw);
    let store = Store::open(&db(&dir)).unwrap();
    assert_eq!(found(&store, "create order"), ["create_order"]);
    write(&store, A, &["cancel_order"]);
    assert_eq!(found(&store, "order"), ["cancel_order"]);
}

/// Functions of which each calls the next one: enough calls for a bulk load.
fn chain(store: &Store) -> Resolved {
    let f = file(C, "orders_api", lang::PYTHON);
    let symbols: Vec<_> = (0..2_501)
        .map(|i| sym(&f, &format!("step_{i}"), kind::FUNCTION, i, i))
        .collect();
    let edges = symbols
        .windows(2)
        .map(|two| edge(&two[0].id, &two[1].id, EdgeType::Calls, 0.95, method::STATIC, C, 1, 1))
        .collect();
    let parsed = ParsedFile {
        file: Some(f),
        symbols,
        ..ParsedFile::default()
    };
    store.insert_parsed(&parsed, COMMIT, NOW).unwrap();
    Resolved {
        edges,
        ..Resolved::default()
    }
}

fn move_by_a_line(calls: &mut Resolved) {
    calls.edges.iter_mut().for_each(|e| e.end_line += 1);
}

/// Whether the next process finds these calls when this one is killed now.
fn assert_on_the_disk(calls: &Resolved, (dir, store): (&TempDir, &Store)) {
    store.put_records(&[note("the last one")]).unwrap();
    let copy = killed(dir);
    let next = Store::open(&db(&copy)).unwrap();
    let from: Vec<String> = calls.edges.iter().map(|e| e.from.clone()).collect();
    let stored = next.edges(&from, &[], Direction::Out).unwrap();
    assert!(sorted(stored) == sorted(calls.edges.clone()));
}

/// LadybugDB has the rows of a bulk load in no log: they are on the disk when the
/// checkpoint after it has gone well.
#[test]
fn edges_that_are_only_in_memory_are_not_called_stored() {
    let (dir, store) = open();
    let mut calls = chain(&store);
    store.replace_edges(&calls, COMMIT, NOW).unwrap();
    move_by_a_line(&mut calls);
    // A checkpoint begins with a file of this name.
    let in_its_way = dir.path().join("graph.lbug.shadow");
    std::fs::create_dir_all(in_its_way.join("kept")).unwrap();
    // The second time nothing differs in memory.
    for _ in 0..2 {
        let error = store.replace_edges(&calls, COMMIT, NOW).expect_err("no checkpoint");
        let start = "the edges cannot be written to the file of the graph: ";
        assert!(format!("{error:#}").starts_with(start), "{error:#}");
        assert_eq!(store.last_edge_changes(), 0);
    }
    std::fs::remove_dir_all(&in_its_way).unwrap();
    store.replace_edges(&calls, COMMIT, NOW).unwrap();
    assert_on_the_disk(&calls, (&dir, &store));
}

/// On a disk that is nearly full the checkpoint after a bulk load can fail.
#[test]
fn stored_edges_are_not_given_up_for_a_bulk_load_without_room_for_it() {
    let (dir, store) = open();
    let mut calls = chain(&store);
    let nearly_full = |calls: &Resolved| {
        // The file says that it is larger than any disk.
        let file = std::fs::OpenOptions::new().write(true).open(db(&dir)).unwrap();
        let size = file.metadata().unwrap().len();
        file.set_len(1 << 43).unwrap();
        store.replace_edges(calls, COMMIT, NOW).unwrap();
        file.set_len(size).unwrap();
    };
    store.replace_edges(&calls, COMMIT, NOW).unwrap();
    assert!(!log(&dir).exists(), "a bulk load writes the log back");
    move_by_a_line(&mut calls);
    nearly_full(&calls);
    assert!(log(&dir).is_file(), "the log has the edges");
    assert_on_the_disk(&calls, (&dir, &store));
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
