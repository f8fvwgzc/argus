//! The records of the desktop app survive a restart and stay apart by kind.

use argus_core::AppRecord;
use argus_store::{GraphStore, Store};

fn record(kind: &str, id: &str, owner: &str, seq: i64, data: &str) -> AppRecord {
    AppRecord {
        kind: kind.into(),
        id: id.into(),
        owner: owner.into(),
        seq,
        updated_at: 100 + seq,
        data: data.into(),
    }
}

#[test]
fn records_are_replaced_listed_in_order_and_kept_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.lbug");
    let store = Store::open(&path).unwrap();
    let quoted = r#"{"title":"it's \"quoted\" \\ ünï"}"#;
    store
        .put_records(&[
            record("issue", "b", "p1", 2, "{}"),
            record("issue", "a", "p1", 1, quoted),
            record("issue", "c", "p2", 1, "{}"),
            record("review", "a", "p1", 9, "{}"),
        ])
        .unwrap();
    store
        .put_records(&[record("issue", "b", "p1", 3, "{\"v\":2}")])
        .unwrap();
    drop(store);

    let store = Store::open(&path).unwrap();
    let ids = |kind: &str, owner: &str, after: i64| -> Vec<String> {
        let found = store.list_records(kind, owner, after).unwrap();
        found.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(ids("issue", "p1", i64::MIN), ["a", "b"]);
    assert_eq!(ids("issue", "", i64::MIN), ["a", "b", "c"]);
    assert_eq!(ids("issue", "p1", 1), ["b"]);
    assert_eq!(store.get_record("issue", "a").unwrap().unwrap().data, quoted);
    assert_eq!(
        store.get_record("issue", "b").unwrap().unwrap().seq,
        3,
        "replaced, not added"
    );
    assert_eq!(store.get_record("note", "a").unwrap(), None);

    store.delete_record("issue", "a").unwrap();
    store.delete_record("issue", "nothing").unwrap();
    assert_eq!(ids("issue", "p1", i64::MIN), ["b"]);
    assert_eq!(
        ids("review", "p1", i64::MIN),
        ["a"],
        "another kind with the same id stays"
    );
    store.delete_records("issue", "p1").unwrap();
    assert_eq!(ids("issue", "", i64::MIN), ["c"]);
}
