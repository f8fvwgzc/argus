//! The check that decides whether a folder is indexed again before an answer.
use argus_retrieve::{index_repo, index_repo_fresh, index_repo_with, refresh_if_stale, Freshness, IndexOptions};
use argus_store::{GraphStore, Store};
use std::time::Duration;

/// A folder that is not a git repository and holds two projects, like a
/// workspace folder with several checkouts in it.
fn workspace() -> (tempfile::TempDir, std::path::PathBuf, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work");
    for (project, file, text) in [
        (
            "shop",
            "cart.py",
            "def add_item(cart, item):\n    return cart + [item]\n",
        ),
        (
            "orders_api",
            "routes.py",
            "def create_order(payload):\n    return payload\n",
        ),
    ] {
        std::fs::create_dir_all(root.join(project)).unwrap();
        std::fs::write(root.join(project).join(file), text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    (dir, root, store)
}

#[test]
fn outside_git_an_unchanged_folder_is_not_indexed_again() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    let mut fresh = Freshness::default();
    // The first check of a process indexes: nothing says the graph is current.
    let first = refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .expect("the first check indexes");
    assert_eq!(first.indexed, 2);
    // Before, every later check ran the index and read every file.
    for _ in 0..3 {
        let again = refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO).unwrap();
        assert!(again.is_none(), "nothing changed: {again:?}");
    }
    // A changed, a new and a deleted file are each seen.
    std::fs::write(
        root.join("shop/cart.py"),
        "def add_item(cart, item):\n    return cart + [item]\n\n\ndef clear(cart):\n    return []\n",
    )
    .unwrap();
    let changed = refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .expect("a changed file is indexed");
    assert_eq!((changed.indexed, changed.unchanged), (1, 1));
    assert_eq!(store.find("clear").unwrap().len(), 1);
    std::fs::write(root.join("orders_api/repo.py"), "def insert_order():\n    return 1\n").unwrap();
    let added = refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .expect("a new file is indexed");
    assert_eq!(added.indexed, 1);
    std::fs::remove_file(root.join("orders_api/repo.py")).unwrap();
    let removed = refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .expect("a deleted file is removed");
    assert_eq!(removed.removed, 1);
    assert!(refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .is_none());
}

#[test]
fn a_folder_indexed_just_now_is_not_indexed_again_by_the_first_check() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    index_repo(&store, &root, &opts).unwrap();
    let mut fresh = Freshness::of(&root, &opts);
    assert!(refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .is_none());
    // Within the interval nothing is looked at; the interval starts when a check ends.
    assert!(!fresh.due(Duration::from_secs(60)));
    assert!(fresh.due(Duration::ZERO));
    std::fs::write(root.join("shop/cart.py"), "def total(cart):\n    return len(cart)\n").unwrap();
    assert!(
        refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::from_secs(60))
            .unwrap()
            .is_none(),
        "not due yet"
    );
    let changed = refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .expect("due and changed");
    assert_eq!(changed.indexed, 1);
}

#[test]
fn a_file_changed_while_the_index_runs_is_indexed_by_the_first_check() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    index_repo(&store, &root, &opts).unwrap();
    std::fs::write(
        root.join("shop/cart.py"),
        "def add_item(cart, item):\n    return cart + [item]\n\n\ndef clear(cart):\n    return []\n",
    )
    .unwrap();
    // The tree is looked at before the run. While the run writes (every file
    // has been read by then), another file is saved.
    let mut fresh = Freshness::of(&root, &opts);
    let calls = std::cell::RefCell::new(Vec::new());
    let report = index_repo_with(&store, &root, &opts, &|on| {
        calls.borrow_mut().push(on);
        if on {
            // Nothing is taken out of the graph before this call.
            assert_eq!(store.find("add_item").unwrap().len(), 1);
            assert_eq!(store.find("create_order").unwrap().len(), 1);
            std::fs::write(
                root.join("orders_api/routes.py"),
                "def create_order(payload):\n    return payload\n\n\ndef cancel_order(order_id):\n    return order_id\n",
            )
            .unwrap();
        }
    })
    .unwrap();
    assert_eq!(report.indexed, 1);
    assert_eq!(
        *calls.borrow(),
        vec![true, false],
        "the write is announced and ended once"
    );
    assert!(
        store.find("cancel_order").unwrap().is_empty(),
        "saved after it was read"
    );
    // Taken after the run, the look would count that file as indexed; taken
    // before, the first check sees it.
    let late = refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .expect("the file saved during the run is indexed");
    assert_eq!(late.indexed, 1);
    assert_eq!(store.find("cancel_order").unwrap().len(), 1);
    // A run that changes nothing announces no write.
    let quiet = std::cell::Cell::new(0);
    index_repo_with(&store, &root, &opts, &|_| quiet.set(quiet.get() + 1)).unwrap();
    assert_eq!(quiet.get(), 0);
}

#[test]
fn an_index_run_hands_back_the_tree_as_it_was_before_it() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    let (report, mut fresh) = index_repo_fresh(&store, &root, &opts).unwrap();
    assert_eq!(report.indexed, 2);
    assert!(refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .is_none());
    std::fs::write(root.join("shop/cart.py"), "def total(cart):\n    return len(cart)\n").unwrap();
    assert!(refresh_if_stale(&store, &root, &opts, &mut fresh, Duration::ZERO)
        .unwrap()
        .is_some());
}
