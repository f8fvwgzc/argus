//! The check that decides whether a folder is indexed again before an answer.
use argus_retrieve::{
    index_repo, index_repo_fresh, index_repo_with, is_current, refresh_if_stale, Freshness, IndexOptions,
};
use argus_store::{GraphStore, Store};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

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

/// After an update of Argus the files are the same and the edges must not be.
#[test]
fn a_graph_made_with_other_rules_is_built_again_once() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    // A file that can never be read must not make every run a full one.
    std::os::unix::fs::symlink(root.join("gone.py"), root.join("shop/broken.py")).unwrap();
    assert_eq!(index_repo(&store, &root, &opts).unwrap().indexed, 2);
    let again = index_repo(&store, &root, &opts).unwrap();
    assert_eq!((again.indexed, again.unchanged), (0, 2), "the same rules");

    // A graph of an older Argus: no record, or one with other numbers.
    let record = store
        .get_record("graph", "rules")
        .unwrap()
        .expect("the rules are noted");
    for older in [None, Some("{\"index\":1,\"resolve\":1}")] {
        store.delete_records("graph", "").unwrap();
        if let Some(data) = older {
            let data = data.to_string();
            store
                .put_records(&[argus_core::AppRecord { data, ..record.clone() }])
                .unwrap();
        }
        let after = index_repo(&store, &root, &opts).unwrap();
        assert_eq!((after.indexed, after.unchanged), (2, 0), "{older:?}");
        assert!(after.stats.is_some(), "the edges are made again");
        assert_eq!(store.find("add_item").unwrap().len(), 1);
        let again = index_repo(&store, &root, &opts).unwrap();
        assert_eq!((again.indexed, again.unchanged), (0, 2), "only once");
    }
}

/// Gives a file the time stamp of a write long ago, like an unpacked archive does.
fn make_old(path: &Path) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
}

#[test]
fn a_graph_made_with_other_rules_is_not_current() {
    let (_dir, root, store) = workspace();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert!(is_current(&store, &root).unwrap());
    store.delete_records("graph", "").unwrap();
    assert!(!is_current(&store, &root).unwrap());
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert!(is_current(&store, &root).unwrap());
}

#[test]
fn a_file_with_an_old_time_stamp_is_seen() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    index_repo(&store, &root, &opts).unwrap();
    let new = root.join("shop/tax.py");
    std::fs::write(&new, "def tax(cart):\n    return 1\n").unwrap();
    make_old(&new);
    assert!(!is_current(&store, &root).unwrap(), "a file that is not stored");
    index_repo(&store, &root, &opts).unwrap();
    assert!(is_current(&store, &root).unwrap());

    // `mv` keeps the time of the write.
    let other = root.with_file_name("cart.py");
    std::fs::write(&other, "def clear(cart):\n    return []\n").unwrap();
    make_old(&other);
    std::fs::rename(&other, root.join("shop/cart.py")).unwrap();
    assert!(
        !is_current(&store, &root).unwrap(),
        "another file in the place of a stored one"
    );
}

#[test]
fn a_file_that_cannot_be_read_is_known_until_it_can() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    let locked = root.join("shop/late.py");
    let allow = |mode| {
        let to = std::os::unix::fs::PermissionsExt::from_mode(mode);
        std::fs::set_permissions(&locked, to).unwrap();
    };
    std::fs::write(&locked, "def late():\n    return 1\n").unwrap();
    make_old(&locked);
    allow(0o000);
    // MATLAB, which is not read.
    std::fs::write(root.join("shop/plot.m"), "function y = plot(x)\n  y = x;\nend\n").unwrap();
    assert!(!is_current(&store, &root).unwrap());
    let report = index_repo(&store, &root, &opts).unwrap();
    assert_eq!((report.indexed, report.failed.len()), (2, 1));
    assert!(is_current(&store, &root).unwrap(), "nothing more can be read");
    // The same after a run that finds nothing to do.
    index_repo(&store, &root, &opts).unwrap();
    assert!(is_current(&store, &root).unwrap());

    allow(0o644);
    assert!(!is_current(&store, &root).unwrap(), "now it can be read");
    assert_eq!(index_repo(&store, &root, &opts).unwrap().indexed, 1);
    assert!(is_current(&store, &root).unwrap());
    std::fs::write(
        root.join("shop/plot.m"),
        "@implementation Plot\n- (void)draw {\n}\n@end\n",
    )
    .unwrap();
    assert!(!is_current(&store, &root).unwrap(), "Objective-C in the same file");
}

#[test]
fn what_was_stored_of_a_file_that_is_no_longer_read_is_gone() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    let plot = root.join("shop/plot.m");
    std::fs::write(&plot, "@implementation Plot\n- (void)draw {\n}\n@end\n").unwrap();
    index_repo(&store, &root, &opts).unwrap();
    assert_eq!(store.find("draw").unwrap().len(), 1);
    std::fs::write(&plot, "function y = plot(x)\n  y = x;\nend\n").unwrap();
    index_repo(&store, &root, &opts).unwrap();
    assert!(store.find("draw").unwrap().is_empty());
    assert!(is_current(&store, &root).unwrap());
}

#[test]
fn a_forced_run_reads_every_file_again() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    index_repo(&store, &root, &opts).unwrap();
    let forced = IndexOptions {
        force_resolve: true,
        ..opts.clone()
    };
    let report = index_repo(&store, &root, &forced).unwrap();
    assert_eq!((report.indexed, report.unchanged), (2, 0));
    assert!(report.stats.is_some());
    assert_eq!(store.find("add_item").unwrap().len(), 1);
    assert!(is_current(&store, &root).unwrap());
    assert_eq!(index_repo(&store, &root, &opts).unwrap().unchanged, 2, "only that run");
}

/// The files are written before the edges, so a process can be stopped with all
/// files stored and the edges of before.
#[test]
fn the_edges_of_a_run_that_was_stopped_are_made_by_the_next_one() {
    let (_dir, root, store) = workspace();
    let opts = IndexOptions::default();
    std::fs::write(
        root.join("shop/cart.py"),
        "def price(item):\n    return 1\n\n\ndef total(cart):\n    return price(cart)\n",
    )
    .unwrap();
    let whole = index_repo(&store, &root, &opts).unwrap().stats;
    store.begin_run(argus_retrieve::unix_now()).unwrap();
    store.replace_edges(&argus_core::Resolved::default(), "", 0).unwrap();
    assert!(!is_current(&store, &root).unwrap());
    let next = index_repo(&store, &root, &opts).unwrap();
    assert_eq!((next.indexed, next.unchanged), (0, 2));
    assert_eq!(next.stats, whole);
    assert!(is_current(&store, &root).unwrap());
    assert!(index_repo(&store, &root, &opts).unwrap().stats.is_none(), "only once");
}

#[test]
fn an_empty_folder_is_current_after_a_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("empty");
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert!(is_current(&store, &root).unwrap());
}
