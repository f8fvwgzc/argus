//! Episodes in a real store: which ones come back, and how they read.
use argus_memory::{episode_lines, forget_episodes, related_episodes, remember_episode, Episode};
use argus_retrieve::budget::count;
use argus_store::{GraphStore, Store};

const T0: i64 = 1_794_441_600; // 2026-11-12

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("app.lbug")).unwrap();
    (dir, store)
}

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn episode(of: &str, title: &str, files: &[&str], contexts: &[&str], at: i64) -> Episode {
    Episode {
        project_id: "p1".into(),
        of: of.into(),
        title: title.into(),
        work: "work".into(),
        model: "GPT-6-Luna · high".into(),
        files: list(files),
        contexts: list(contexts),
        ok: true,
        at,
        ..Episode::default()
    }
}

/// The issues of what is related to new work of the issue `new`.
fn related(store: &Store, text: &str, files: &[&str], contexts: &[&str], limit: usize) -> Vec<String> {
    let found = related_episodes(store, "p1", text, &list(files), &list(contexts), "new", limit);
    found.into_iter().map(|e| e.of).collect()
}

#[test]
fn what_shares_files_contexts_or_rare_words_comes_back() {
    let (_dir, store) = store();
    for episode in [
        episode("files", "Tidy", &["src/pay.rs", "src/b.rs"], &[], T0),
        episode("context", "Other", &[], &["c1"], T0 + 1),
        episode("old-words", "Retry the webhook", &[], &[], T0 + 2),
        episode("new-words", "Webhook signature", &[], &[], T0 + 3),
        episode("nothing", "Colours of the sidebar", &["src/ui.rs"], &["c2"], T0 + 4),
        // The conversation of the issue itself has these.
        episode("new", "Webhook", &["src/pay.rs"], &["c1"], T0 + 5),
        Episode {
            project_id: "p2".into(),
            ..episode("elsewhere", "Webhook", &["src/pay.rs"], &["c1"], T0 + 6)
        },
    ] {
        remember_episode(&store, &episode).unwrap();
    }
    let text = "The webhook is sent twice";
    assert_eq!(
        related(&store, text, &["src/pay.rs"], &["c1"], 9),
        ["files", "context", "new-words", "old-words"]
    );
    assert_eq!(related(&store, text, &["src/pay.rs"], &["c1"], 2), ["files", "context"]);
    assert!(related(&store, "Something else entirely", &[], &[], 9).is_empty());
}

#[test]
fn a_word_that_most_episodes_have_says_nothing() {
    let (_dir, store) = store();
    for n in 0..6 {
        let title = if n == 0 { "Checkout totals" } else { "Checkout" };
        remember_episode(&store, &episode(&format!("i{n}"), title, &[], &[], T0 + n)).unwrap();
    }
    assert_eq!(related(&store, "checkout totals", &[], &[], 9), ["i0"]);
}

#[test]
fn a_project_keeps_its_newest_episodes() {
    let (_dir, store) = store();
    for n in 0..505 {
        let long = Episode {
            asked: "word ".repeat(1_000),
            answer: format!("{} the end", "x".repeat(5_000)),
            ..episode(&format!("i{n}"), "Same", &["a.rs"], &[], T0 + n)
        };
        remember_episode(&store, &long).unwrap();
    }
    let records = store.list_records("episode", "p1", i64::MIN).unwrap();
    assert_eq!((records.len(), records[0].seq), (500, T0 + 5));
    assert!(records.iter().all(|r| r.data.len() < 4_000), "a long text is cut");
    let newest = related_episodes(&store, "p1", "", &list(&["a.rs"]), &[], "", 1);
    assert_eq!(newest[0].of, "i504");
    assert!(newest[0].answer.ends_with("the end"));
}

#[test]
fn what_was_deleted_never_comes_back() {
    let (_dir, store) = store();
    for episode in [
        episode("deleted", "A secret", &["a.rs"], &[], T0),
        episode("deleted", "More of it", &["a.rs"], &[], T0 + 1),
        episode("kept", "Other", &["a.rs"], &[], T0 + 2),
        Episode {
            project_id: "p2".into(),
            ..episode("deleted", "Of another project", &["a.rs"], &[], T0)
        },
    ] {
        remember_episode(&store, &episode).unwrap();
    }
    forget_episodes(&store, "p1", "deleted").unwrap();
    assert_eq!(related(&store, "", &["a.rs"], &[], 9), ["kept"]);
    assert_eq!(store.list_records("episode", "p2", i64::MIN).unwrap().len(), 1);
}

#[test]
fn lines_for_a_brief() {
    let done = Episode {
        asked: "Make the\nlogin work again".into(),
        answer: "The token was never renewed.\n\nFixed in `renew`.".into(),
        ..episode(
            "i1",
            "Fix the login",
            &["a.rs", "b.rs", "c.rs", "d.rs", "e.rs", "f.rs"],
            &[],
            T0,
        )
    };
    let stopped = Episode {
        ok: false,
        work: "plan".into(),
        ..episode("i2", "Roles", &[], &[], T0 + 86_400)
    };
    let first = "- 2026-11-12, work on \"Fix the login\" by GPT-6-Luna · high. Files: a.rs, b.rs, c.rs, d.rs, e.rs \
                 and 1 more. Asked: Make the login work again. Answer: The token was never renewed. Fixed in `renew`.\n";
    let second = "- 2026-11-13, plan on \"Roles\" by GPT-6-Luna · high, not finished\n";
    let both = [done, stopped];
    assert_eq!(episode_lines(&both, 600), format!("{first}{second}"));
    // What does not fit is left out whole.
    assert_eq!(episode_lines(&both, count(first) - 1), second);
    assert_eq!(episode_lines(&both, 0), "");
    assert_eq!(episode_lines(&[], 600), "");
}
