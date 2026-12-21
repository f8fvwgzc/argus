//! A graph copied for another checkout of the same code.

mod common;

use argus_core::{kind, lang, AppRecord, ParsedFile};
use argus_store::{GraphStore, Store};
use common::{file, open, sym, COMMIT, NOW};
use std::path::{Path, PathBuf};

fn write(store: &Store, path: &str, name: &str) {
    let f = file(path, "orders_api", lang::PYTHON);
    let parsed = ParsedFile {
        symbols: vec![sym(&f, name, kind::FUNCTION, 1, 5)],
        file: Some(f),
        ..ParsedFile::default()
    };
    store.insert_parsed(&parsed, COMMIT, NOW).unwrap();
}

fn record(kind: &str) -> AppRecord {
    AppRecord {
        kind: kind.into(),
        id: "1".into(),
        ..AppRecord::default()
    }
}

const PATH_TO_OPEN: &str = "ARGUS_TEST_OPEN_IN_ANOTHER_PROCESS";

/// Not a test of its own: the second process of the one below.
#[test]
fn another_process() {
    if let Some(path) = std::env::var_os(PATH_TO_OPEN) {
        let error = Store::open(&PathBuf::from(path)).expect_err("the first process holds the file");
        assert!(format!("{error:#}").to_lowercase().contains("lock"), "{error:#}");
    }
}

fn is_refused_to_another_process(db: &Path) -> bool {
    let mut other = std::process::Command::new(std::env::current_exe().unwrap());
    let run = other.args(["--exact", "another_process"]).env(PATH_TO_OPEN, db);
    run.output().unwrap().status.success()
}

#[test]
fn an_open_graph_is_copied_and_stays_as_it_was() {
    let (dir, store) = open();
    write(&store, "orders_api/a.py", "create_order");
    store.set_repository("/src/shop", COMMIT).unwrap();
    let run = store.begin_run(NOW).unwrap();
    store.finish_run(&run, NOW, "ok", 1).unwrap();
    store.put_records(&[record("graph"), record("note")]).unwrap();
    let to = dir.path().join("trees/fast/graph.lbug");
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();

    assert!(store.copy_code(&to, "graph", NOW + 1).unwrap());
    let copy = Store::open(&to).unwrap();
    assert_eq!(copy.file_hashes().unwrap(), store.file_hashes().unwrap());
    assert_eq!(copy.search("create_order", 5).unwrap()[0].name, "create_order");
    assert!(copy.get_record("graph", "1").unwrap().is_some());
    assert!(copy.get_record("note", "1").unwrap().is_none());
    assert!(copy.repository().unwrap().is_none());
    let begun = copy.last_run().unwrap().unwrap();
    assert_eq!((begun.started_at, begun.finished_at), (NOW + 1, 0));

    // Both are written to from here on, each for itself.
    write(&copy, "orders_api/b.py", "cancel_order");
    write(&store, "orders_api/c.py", "ship_order");
    assert_eq!(copy.file_hashes().unwrap().len(), 2);
    assert!(store.get_record("note", "1").unwrap().is_some());
    assert_eq!(store.repository().unwrap().unwrap().0, "/src/shop");
    assert_eq!(store.last_run().unwrap().unwrap().status, "ok");
    assert!(is_refused_to_another_process(&dir.path().join("graph.lbug")));

    let error = store.copy_code(&to, "graph", NOW).unwrap_err();
    assert!(format!("{error:#}").contains("already"), "{error:#}");
}

#[test]
fn what_a_stopped_copy_left_is_not_taken_for_the_graph() {
    let (dir, store) = open();
    write(&store, "orders_api/a.py", "create_order");
    let to = dir.path().join("copy.lbug");
    let left = dir.path().join("copy.lbug.copying");
    std::fs::create_dir(&left).unwrap();
    std::fs::write(left.join("graph.lbug"), "half of it").unwrap();
    std::fs::write(left.join("graph.lbug.wal"), "a log").unwrap();
    assert!(store.copy_code(&to, "graph", NOW).unwrap());
    assert!(!left.exists());
    assert_eq!(Store::open(&to).unwrap().file_hashes().unwrap().len(), 1);
}
