//! Retain, recall and pages against a real store with an indexed repository.
use argus_core::{file_id, memory_kind};
use argus_memory::*;
use argus_retrieve::{budget::count, index_repo, IndexOptions};
use argus_store::{GraphStore, Store};
use std::path::Path;

const DAY: i64 = 86_400;
const T0: i64 = 1_794_441_600; // 2026-11-12

fn indexed() -> (tempfile::TempDir, Store) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot");
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

fn fact(text: &str, kind: &str, key: &str, tags: &[&str]) -> RetainInput {
    RetainInput {
        text: text.into(),
        kind: kind.into(),
        key: key.into(),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        source: "test".into(),
        valid_at: None,
    }
}

#[test]
fn a_fact_is_stored_once_confirmed_by_repeats_and_superseded_by_key() {
    let (_dir, store) = indexed();
    let text = "create_order must reject an empty payload; the check lives in orders_api/routes.py";
    let first = retain(
        &store,
        &fact(text, memory_kind::DECISION, "orders.validation", &["Decision"]),
        T0,
    )
    .unwrap();
    assert_eq!(first.outcome, Outcome::Stored);
    let handler = store.find("orders_api.routes.create_order").unwrap()[0].id.clone();
    assert!(
        first.links.contains(&handler) && first.links.contains(&file_id("orders_api/routes.py")),
        "{:?}",
        first.links
    );

    // The same statement again, and a near copy of it, confirm the stored fact.
    let again = retain(
        &store,
        &fact(&format!("  {text}. "), memory_kind::DECISION, "orders.validation", &[]),
        T0 + 60,
    )
    .unwrap();
    assert_eq!(
        (again.outcome, again.id.as_str()),
        (Outcome::Repeated, first.id.as_str())
    );
    let typo = retain(
        &store,
        &fact(&text.replace("payload", "payloud"), memory_kind::DECISION, "", &[]),
        T0 + 120,
    )
    .unwrap();
    assert_eq!((typo.outcome, typo.id.as_str()), (Outcome::Repeated, first.id.as_str()));
    let stored = &store.get_memories(std::slice::from_ref(&first.id)).unwrap()[0];
    assert_eq!(
        (stored.proof_count, stored.tags.as_slice(), stored.expired_at),
        (3, ["decision".to_string()].as_slice(), 0)
    );
    assert_eq!(store.memory_counts().unwrap(), (1, 0));

    // A different statement about the same thing closes the old one. Nothing is deleted.
    let newer = retain(
        &store,
        &fact(
            "create_order validates the payload with a pydantic model in orders_api/schemas.py",
            memory_kind::DECISION,
            "orders.validation",
            &[],
        ),
        T0 + DAY,
    )
    .unwrap();
    assert_eq!(newer.outcome, Outcome::Superseded(vec![first.id.clone()]));
    let old = &store.get_memories(std::slice::from_ref(&first.id)).unwrap()[0];
    assert_eq!((old.invalid_at, old.expired_at), (T0 + DAY, T0 + DAY));
    assert_eq!(store.memory_counts().unwrap(), (1, 1));

    // Recall returns what holds now.
    let found = recall(
        &store,
        "how is the payload of create_order validated?",
        &RecallOptions {
            now: T0 + 2 * DAY,
            ..RecallOptions::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(found.items[0].memory.id, newer.id);
    assert!(
        found.items.iter().all(|i| i.memory.id != first.id),
        "a superseded fact is not recalled"
    );
    assert!(
        found
            .text
            .starts_with("- [decision] create_order validates the payload with a pydantic model"),
        "{}",
        found.text
    );
    assert!(found.text.contains("(orders.validation; 2026-11-13)"), "{}", found.text);
    assert_eq!(found.tokens, count(&found.text));
}

#[test]
fn what_is_not_a_fact_is_refused() {
    let (_dir, store) = indexed();
    assert!(retain(&store, &fact("   ", "", "", &[]), T0).is_err());
    assert!(retain(&store, &fact("x", "rumour", "", &[]), T0)
        .unwrap_err()
        .to_string()
        .contains("unknown kind"));
    assert!(retain(&store, &fact(&"long ".repeat(500), "", "", &[]), T0)
        .unwrap_err()
        .to_string()
        .contains("one statement"));
    assert_eq!(store.memory_counts().unwrap(), (0, 0));
    // An empty kind is a world fact; a plain word is not linked to code.
    let kept = retain(
        &store,
        &fact("Deploys happen on Tuesdays and the order of steps matters", "", "", &[]),
        T0,
    )
    .unwrap();
    assert!(kept.links.is_empty(), "{:?}", kept.links);
    assert_eq!(store.get_memories(&[kept.id]).unwrap()[0].kind, memory_kind::WORLD);
}

#[test]
fn recall_finds_facts_by_the_code_they_mention_and_keeps_to_its_budget() {
    let (_dir, store) = indexed();
    // No word in common with the query below; linked to the consumer's file.
    retain(
        &store,
        &fact(
            "notifier/src/consumer.ts acks a message only after the mail went out",
            memory_kind::CONVENTION,
            "",
            &["convention"],
        ),
        T0,
    )
    .unwrap();
    for i in 0..30 {
        retain(
            &store,
            &fact(
                &format!(
                    "Unrelated operational note number {i}: rotate the staging credentials of vendor {i} every quarter"
                ),
                memory_kind::WORLD,
                "",
                &[],
            ),
            T0 + i,
        )
        .unwrap();
    }
    let opts = RecallOptions {
        now: T0 + DAY,
        ..RecallOptions::default()
    };
    let found = recall(&store, "handleOrderCreated should retry", &opts, None).unwrap();
    assert!(
        found
            .items
            .iter()
            .any(|i| i.memory.text.starts_with("notifier/src/consumer.ts acks")),
        "found through the file the symbol is in:\n{}",
        found.text
    );

    // A small budget: fewer facts, the count of the rest, and never nothing.
    let tight = recall(
        &store,
        "rotate the staging credentials",
        &RecallOptions {
            budget: 60,
            ..opts.clone()
        },
        None,
    )
    .unwrap();
    assert!(
        tight.tokens <= 60 && tight.omitted > 0 && !tight.items.is_empty(),
        "{} tokens, {} omitted",
        tight.tokens,
        tight.omitted
    );
    let all = RecallOptions {
        budget: tight.needed,
        ..opts.clone()
    };
    let all = recall(&store, "rotate the staging credentials", &all, None).unwrap();
    assert_eq!((all.omitted, all.items.len()), (0, tight.items.len() + tight.omitted));
    let one = recall(
        &store,
        "rotate the staging credentials",
        &RecallOptions {
            budget: 1,
            ..opts.clone()
        },
        None,
    )
    .unwrap();
    assert_eq!(one.items.len(), 1, "the best fact is always returned");
    // Kind and tag filters.
    let only = recall(
        &store,
        "credentials consumer",
        &RecallOptions {
            kinds: vec![memory_kind::CONVENTION.to_string()],
            ..opts.clone()
        },
        None,
    )
    .unwrap();
    assert!(!only.items.is_empty() && only.items.iter().all(|i| i.memory.kind == memory_kind::CONVENTION));
    let none = recall(
        &store,
        "zzzqqq",
        &RecallOptions {
            tags: vec!["no-such-tag".to_string()],
            ..opts
        },
        None,
    )
    .unwrap();
    assert!(none.items.is_empty() && none.text.is_empty());
}

#[test]
fn pages_follow_the_facts_and_are_written_only_when_they_change() {
    let (dir, store) = indexed();
    assert!(refresh_pages(&store, T0).unwrap().is_empty(), "no facts, no pages");
    let old = retain(
        &store,
        &fact(
            "Tokens expire after 15 minutes",
            memory_kind::DECISION,
            "auth.token-expiry",
            &[],
        ),
        T0,
    )
    .unwrap();
    retain(
        &store,
        &fact(
            "Handlers stay thin; logic lives in services",
            memory_kind::CONVENTION,
            "",
            &[],
        ),
        T0,
    )
    .unwrap();
    let mut written = refresh_pages(&store, T0 + 1).unwrap();
    written.sort();
    assert_eq!(written, ["conventions", "decisions"]);
    assert!(refresh_pages(&store, T0 + 2).unwrap().is_empty(), "nothing changed");

    // A superseding fact rewrites the page it is on, and only that page.
    retain(
        &store,
        &fact(
            "Tokens expire after 45 minutes",
            memory_kind::DECISION,
            "auth.token-expiry",
            &[],
        ),
        T0 + DAY,
    )
    .unwrap();
    assert_eq!(refresh_pages(&store, T0 + DAY).unwrap(), ["decisions"]);
    let page = store.get_page("decisions").unwrap().unwrap();
    assert!(
        page.body.contains("Tokens expire after 45 minutes") && !page.body.contains("15 minutes"),
        "{}",
        page.body
    );
    assert_eq!(
        (page.kind.as_str(), page.last_memory_seen_at),
        (MEMORY_PAGE_KIND, T0 + DAY)
    );
    assert!(store.get_memories(&[old.id]).unwrap()[0].expired_at != 0);

    // Search answers with a snippet; export mirrors pages to files once.
    let hits = search_pages(&store, "token expiry", 5).unwrap();
    assert_eq!(hits[0].slug, "decisions");
    assert!(
        hits[0].snippet.contains("Tokens expire after 45 minutes")
            && hits[0].snippet.chars().count() <= SNIPPET_CHARS + 4,
        "{:?}",
        hits[0]
    );
    let out = dir.path().join("pages");
    assert!(export_pages(&store, &out).unwrap() >= 2);
    assert_eq!(
        export_pages(&store, &out).unwrap(),
        0,
        "unchanged pages are not rewritten"
    );
    let file = std::fs::read_to_string(out.join("decisions.md")).unwrap();
    assert!(
        file.starts_with("---\ntitle: \"Decisions\"\nslug: decisions\nkind: memory\n")
            && file.contains("- Tokens expire after 45 minutes"),
        "{file}"
    );
}

fn git(dir: &Path, args: &[&str]) {
    git_at(dir, T0, args);
}

/// As `git` does it at the time `at`, in unix seconds.
fn git_at(dir: &Path, at: i64, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args([
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_AUTHOR_DATE", format!("{at} +0000"))
        .env("GIT_COMMITTER_DATE", format!("{at} +0000"))
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn commits_and_merged_pull_requests_are_remembered_with_their_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    std::fs::write(
        root.join("pricing.py"),
        "def apply_discount(total, code):\n    return total\n",
    )
    .unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "Add pricing"]);
    git(&root, &["checkout", "-q", "-b", "fix-discount"]);
    std::fs::write(
        root.join("pricing.py"),
        "def apply_discount(total, code):\n    if code is None:\n        raise ValueError(code)\n    return total\n",
    )
    .unwrap();
    git(&root, &["commit", "-q", "-am", "Reject unknown discount codes"]);
    git(&root, &["checkout", "-q", "main"]);
    git(
        &root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "fix-discount",
            "-m",
            "Merge pull request #7 from fix-discount",
        ],
    );

    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 3);
    assert_eq!(
        ingest_repo_history(&store, &root, T0).unwrap(),
        0,
        "nothing new: one lookup"
    );

    let merged = store.recent_memories(None, &["merge".to_string()], 5).unwrap();
    assert_eq!(merged.len(), 1);
    assert!(
        merged[0].text.starts_with("Merged ")
            && merged[0]
                .text
                .contains(": Merge pull request #7 from fix-discount (changed pricing.py)"),
        "{}",
        merged[0].text
    );
    assert_eq!(merged[0].links, vec![file_id("pricing.py")]);

    // Asking about the code brings its history along.
    let found = recall(
        &store,
        "apply_discount should accept lowercase codes",
        &RecallOptions {
            now: T0,
            ..RecallOptions::default()
        },
        None,
    )
    .unwrap();
    assert!(found.text.contains("Reject unknown discount codes"), "{}", found.text);

    // A new commit is picked up on the next call.
    std::fs::write(
        root.join("pricing.py"),
        "def apply_discount(total, code):\n    return round(total, 2)\n",
    )
    .unwrap();
    git(&root, &["commit", "-q", "-am", "Round totals"]);
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 1);
}

#[test]
fn the_commits_of_a_branch_that_is_merged_later_are_remembered_too() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    let commit = |day: i64, file: &str, subject: &str| {
        std::fs::write(root.join(file), format!("# {subject}\n")).unwrap();
        git(&root, &["add", "-A"]);
        git_at(&root, T0 + day * DAY, &["commit", "-q", "-m", subject]);
    };
    commit(1, "pricing.py", "Add pricing");
    git(&root, &["checkout", "-q", "-b", "fix-discount"]);
    commit(2, "discount.py", "Reject unknown discount codes");
    commit(3, "discount.py", "Name the code that is not known");
    git(&root, &["checkout", "-q", "main"]);
    commit(4, "totals.py", "Round totals");

    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 2, "those of main");

    // The commits of the branch are older than the newest one that is known.
    let merge = ["merge", "-q", "--no-ff", "fix-discount", "-m", "Merge pull request #7"];
    git_at(&root, T0 + 5 * DAY, &merge);
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 3);
    let facts = store.recent_memories(None, &["commit".to_string()], 10).unwrap();
    let subjects: Vec<&str> = facts
        .iter()
        .map(|fact| fact.text.split_once(": ").unwrap().1.split_once(" (").unwrap().0)
        .collect();
    assert_eq!(
        subjects,
        [
            "Merge pull request #7",
            "Round totals",
            "Name the code that is not known",
            "Reject unknown discount codes",
            "Add pricing"
        ]
    );
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 0);
}

#[test]
fn the_history_is_read_once_also_when_the_newest_commit_is_no_fact() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("app")).unwrap();
    git(&root, &["init", "-q"]);
    let commit = |file: &str| {
        std::fs::write(root.join(file), file).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", file]);
        argus_index::git::head_commit(&root).unwrap()
    };
    let first = commit("app/orders.py");
    commit("README.md");
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    let read = |folder: &Path| ingest_repo_history(&store, folder, T0);
    assert_eq!(
        read(&root.join("app")).unwrap(),
        1,
        "the newest one changed nothing there"
    );

    // No commit before the newest one can be read any more.
    let object = root.join(".git/objects").join(&first[..2]).join(&first[2..]);
    let aside = dir.path().join("aside");
    std::fs::rename(&object, &aside).unwrap();
    assert_eq!(read(&root.join("app")).unwrap(), 0);
    assert!(read(&root).is_err(), "another folder has a history of its own");

    std::fs::rename(&aside, &object).unwrap();
    assert_eq!(read(&root).unwrap(), 1);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "Run the checks again"]);
    commit("app/refunds.py");
    assert_eq!(read(&root.join("app")).unwrap(), 1);
}

#[test]
fn a_changed_value_supersedes_instead_of_merging() {
    let (_dir, store) = indexed();
    let memo = |n: u32| {
        format!("The nightly export job writes its summary to the shared bucket and then notifies the team channel memo {n}")
    };
    let mut ids: Vec<String> = Vec::new();
    for n in 1..=3u32 {
        let r = retain(
            &store,
            &fact(&memo(n), memory_kind::DECISION, "export.summary", &[]),
            T0 + i64::from(n) * 60,
        )
        .unwrap();
        let expected = match ids.last() {
            None => Outcome::Stored,
            Some(prev) => Outcome::Superseded(vec![prev.clone()]),
        };
        assert_eq!(r.outcome, expected, "memo {n}");
        ids.push(r.id);
    }
    assert_eq!(store.memory_counts().unwrap(), (1, 2));
    let found = recall(
        &store,
        "what does the nightly export job do with its summary?",
        &RecallOptions {
            now: T0 + DAY,
            ..RecallOptions::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(found.items[0].memory.text, memo(3));
    for m in store.get_memories(&ids).unwrap() {
        assert_ne!(m.proof_count, 4, "no fact absorbed the others");
    }

    // The same text twice is still one fact with two proofs.
    let once = retain(
        &store,
        &fact(&memo(3), memory_kind::DECISION, "export.summary", &[]),
        T0 + 600,
    )
    .unwrap();
    assert_eq!((once.outcome, once.id.as_str()), (Outcome::Repeated, ids[2].as_str()));
    assert_eq!(store.get_memories(&ids[2..]).unwrap()[0].proof_count, 2);
}

// ---- the relevance floor: recency re-ranks, it never admits ------------------

/// 12 unrelated commit facts, oldest first, then one convention that is the oldest of all.
/// Returns the commit ids oldest first and the convention id.
fn commit_corpus(store: &Store) -> (Vec<String>, String) {
    let convention = retain(
        store,
        &fact(
            "Handlers stay thin; logic lives in services",
            memory_kind::CONVENTION,
            "",
            &["convention"],
        ),
        T0 - 100,
    )
    .unwrap()
    .id;
    let commits = (0..12)
        .map(|i| {
            let r = retain(
                store,
                &fact(
                    &format!("Commit {i} changed file_{i}.py"),
                    memory_kind::EXPERIENCE,
                    "",
                    &[],
                ),
                T0 + i,
            )
            .unwrap();
            assert_eq!(r.outcome, Outcome::Stored, "commit {i} is its own fact");
            r.id
        })
        .collect();
    (commits, convention)
}

fn pack_options() -> RecallOptions {
    RecallOptions {
        now: T0 + DAY,
        limit: 8,
        ..RecallOptions::default()
    }
}

fn ids(found: &Recall) -> Vec<String> {
    found.items.iter().map(|i| i.memory.id.clone()).collect()
}

/// A commit names its files, so three of them match a request better than the
/// one sentence that somebody decided, and would fill the room for memories.
#[test]
fn commits_leave_room_for_the_decision_a_request_is_about() {
    let (_dir, store) = indexed();
    let commits: Vec<String> = (1..5)
        .map(|i| {
            let files: Vec<String> = (0..9)
                .map(|f| format!("loans/returned_book_{i}_{f}/next_reader.py"))
                .collect();
            let text = format!(
                "Commit 0{i}: a returned book, the next reader (changed {})",
                files.join(", ")
            );
            retain(&store, &fact(&text, memory_kind::EXPERIENCE, "", &[]), T0 + i)
                .unwrap()
                .id
        })
        .collect();
    let known = |kind: &str, text: &str| retain(&store, &fact(text, kind, "", &[]), T0 - DAY).unwrap().id;
    let decided = known(
        memory_kind::DECISION,
        "A book goes back to its own library, unless a reader waits",
    );
    let within = |budget: usize| {
        let opts = RecallOptions {
            budget,
            limit: 40,
            ..pack_options()
        };
        recall(&store, "Hold a returned book for the next reader", &opts, None).unwrap()
    };
    let of_commits = |found: &Recall| ids(found).iter().filter(|id| commits.contains(id)).count();

    let all = within(4000);
    assert_eq!((all.items.len(), all.omitted), (5, 0), "{}", all.text);
    assert!(commits.contains(&ids(&all)[0]), "a commit matches best:\n{}", all.text);
    // Exactly the room of three commits: the decision takes the place of one.
    let a_commit = all.text.lines().map(|line| count(line) + 1).max().unwrap();
    let tight = within(3 * a_commit);
    assert!(ids(&tight).contains(&decided), "{}", tight.text);
    assert_eq!((of_commits(&tight), tight.omitted), (2, 2), "{}", tight.text);
    assert!(
        commits.contains(&ids(&tight)[0]),
        "told in the order of their rank:\n{}",
        tight.text
    );

    // Where the newest facts are admitted too, being new keeps no room for them.
    for i in 0..12 {
        let text = format!("Invoices are rounded to whole cents, rule {i}");
        retain(&store, &fact(&text, memory_kind::DECISION, "", &[]), T0 + 100 + i).unwrap();
    }
    let opts = RecallOptions {
        budget: 3 * a_commit,
        limit: 40,
        admit_recent_only: true,
        ..pack_options()
    };
    let asked = recall(&store, "Hold a returned book for the next reader", &opts, None).unwrap();
    assert!(ids(&asked).contains(&decided), "{}", asked.text);
    assert_eq!((of_commits(&asked), asked.recency_only), (2, 12), "{}", asked.text);

    // However much is known, half of the room is left for what was done.
    for i in 0..30 {
        let text = format!("Shelf {i}: a returned book waits there for the next reader until noon of day {i}");
        known(memory_kind::WORLD, &text);
    }
    let many = within(4 * a_commit);
    assert_eq!(of_commits(&many), 2, "{}", many.text);
    assert!(many.items.len() > 4 && many.omitted > 10, "{}", many.text);
}

fn commit(sha: &str, subject: &str, files: &[&str]) -> Commit {
    Commit {
        sha: sha.into(),
        time: T0,
        subject: subject.into(),
        files: files.iter().map(|f| f.to_string()).collect(),
        merge: subject.starts_with("Merge"),
    }
}

/// The hashes of the commits that a request is told of, as git shortens them.
fn commits_told(store: &Store, request: &str) -> Vec<String> {
    let found = recall(store, request, &pack_options(), None).unwrap();
    let keys = found.items.iter().filter_map(|i| i.memory.key.strip_prefix("commit:"));
    keys.map(|sha| sha[..7].to_string()).collect()
}

/// `Change the text` shares a word with `(changed website/src/slip.ts)`, as with every commit.
#[test]
fn a_request_is_told_only_of_the_commits_it_is_about() {
    let (_dir, store) = indexed();
    let commits = [
        commit("3470b37d7f7a1", "A slip to print", &["website/src/slip.ts"]),
        commit(
            "4fcc5d55f8782",
            "Opening hours",
            &["db/migrations/005_opening_hours.sql"],
        ),
        commit("55bd55c9a1b23", "Refuse what has no lines", &["orders_api/routes.py"]),
        commit(
            "22f2c225d6504",
            "Merge pull request #45 from dev/rounding",
            &["pricing/total.ts"],
        ),
    ];
    assert_eq!(ingest_commits(&store, &commits, T0).unwrap(), 4);
    let convention = "The message of a commit says why it was made, not what it changed";
    retain(&store, &fact(convention, memory_kind::CONVENTION, "", &[]), T0).unwrap();
    let nothing: [&str; 0] = [];

    // Words that every commit has, and one word of several: that is no commit about it.
    assert_eq!(commits_told(&store, "Change the text, commit it and merge"), nothing);
    assert_eq!(commits_told(&store, "Change the hours of the clerk"), nothing);
    // Its title and its files say the same, or have the only word that tells something.
    assert_eq!(commits_told(&store, "Print the slip in colour"), ["3470b37"]);
    assert_eq!(commits_told(&store, "Change the hours"), ["4fcc5d5"]);
    // It changed the file that the request starts from.
    assert_eq!(commits_told(&store, "Change create_order so that it logs"), ["55bd55c"]);
    for request in ["Explain orders_api/routes.py", "Count the lines in routes.py:3"] {
        assert_eq!(commits_told(&store, request), ["55bd55c"], "{request}");
    }
    // Another file is named, or other code: the words lead to what is not about it.
    for request in [
        "Explain orders_api/repo.py",
        "Print more in website/src/pricing.ts",
        "Refuse more in `connect`",
    ] {
        assert_eq!(commits_told(&store, request), nothing, "{request}");
    }
    // The request names it.
    assert_eq!(commits_told(&store, "Revert 3470b37"), ["3470b37"]);
    assert_eq!(commits_told(&store, "What did #45 change?"), ["22f2c22"]);
    assert_eq!(commits_told(&store, "What did #46 change?"), nothing);
    // First, also where the search finds another one twice, by its words and by its code.
    let told = commits_told(&store, "Undo #45, create_order must refuse what has no lines");
    assert_eq!(told, ["22f2c22", "55bd55c"]);
    // Only the search leads to its file. A long number is no hash.
    for request in ["How is an order created?", "10002345 was not created"] {
        assert_eq!(commits_told(&store, request), ["55bd55c"], "{request}");
    }
    // Where a commit is named, the search counts no more, unless the request says more than that.
    assert_eq!(commits_told(&store, "What did #45 create?"), ["22f2c22"]);
    assert_eq!(
        commits_told(&store, "Order #45 was created twice, stop it"),
        ["22f2c22", "55bd55c"]
    );

    // A fact may well be about commits, and who asks for changes gets the newest.
    let found = recall(&store, "Commit this change", &pack_options(), None).unwrap();
    assert!(
        found.items.len() == 1 && found.text.contains(convention),
        "{}",
        found.text
    );
    let asked = RecallOptions {
        admit_recent_only: true,
        ..pack_options()
    };
    let found = recall(&store, "what changed", &asked, None).unwrap();
    assert_eq!(found.items.len(), 5, "{}", found.text);
}

/// Seventy commits have a word of the request, and more of it than the decision has. None is about it.
#[test]
fn commits_do_not_keep_a_decision_out_that_a_request_shares_a_word_with() {
    let (_dir, store) = indexed();
    let commits: Vec<Commit> = (0..70)
        .map(|n| {
            commit(
                &format!("{n:07}abcde"),
                "Pickup",
                &[&format!("db/migrations/{n:03}_pickup.sql")],
            )
        })
        .collect();
    assert_eq!(ingest_commits(&store, &commits, T0).unwrap(), 70);
    let decision = "Whoever writes to a customer does it in the language of the customer, also in the notice for a \
                    pickup, in a reminder and in an invoice";
    retain(&store, &fact(decision, memory_kind::DECISION, "", &[]), T0).unwrap();
    let found = recall(&store, "Change the colour of the pickup page", &pack_options(), None).unwrap();
    let text = &found.text;
    assert!(found.items.len() == 1 && text.contains(decision), "{text}");

    // Who asks for what is known gets it too, beside the commits.
    let asked = RecallOptions {
        admit_recent_only: true,
        ..pack_options()
    };
    let found = recall(&store, "what is known about pickup", &asked, None).unwrap();
    let text = &found.text;
    assert!(found.items.len() > 1 && text.contains(decision), "{text}");
}

/// The same where both are found by the code that the request starts from.
#[test]
fn commits_do_not_keep_a_decision_out_that_mentions_the_code_of_a_request() {
    let (_dir, store) = indexed();
    let commits: Vec<Commit> = (0..70)
        .map(|n| commit(&format!("{n:07}abcde"), "Step", &["orders_api/repo.py"]))
        .collect();
    assert_eq!(ingest_commits(&store, &commits, T0).unwrap(), 70);
    let decision = "One session stays open for the whole process, see `orders_api/repo.py`";
    // Older than the commits.
    retain(&store, &fact(decision, memory_kind::DECISION, "", &[]), T0 - DAY).unwrap();
    let text = recall(&store, "Make connect faster", &pack_options(), None)
        .unwrap()
        .text;
    assert!(text.contains(decision), "{text}");
}

/// The search leads to none of them: its words have no digits, and seventy commits have the others.
#[test]
fn a_commit_that_a_request_names_is_told_first_and_alone_when_nothing_else_is_named() {
    let (_dir, store) = indexed();
    let commits: Vec<Commit> = (0..70)
        .map(|n| {
            commit(
                &format!("{n:03}4fcc5d55f8"),
                &format!("Change the connection (#{})", 100 + n),
                &["orders_api/repo.py"],
            )
        })
        .collect();
    assert_eq!(ingest_commits(&store, &commits, T0).unwrap(), 70);
    for request in [
        "What did 0124fcc change?",
        "What did #112 change?",
        "Revert 0124fcc5d55f8, it broke connect",
        "Revert #112, it broke `connect` in orders_api/repo.py",
    ] {
        let told = commits_told(&store, request);
        assert_eq!(told[0], "0124fcc", "{request}: {told:?}");
        // The search leads to `connect` for the third one too, but that one is about its commit.
        let others = if request.contains("`connect`") { 2 } else { 0 };
        assert_eq!(told.len(), 1 + others, "{request}: {told:?}");
    }
    let told = commits_told(&store, "Compare 0124fcc, 0134fcc and #114");
    assert_eq!(told.len(), 3, "{told:?}");
    // One that Argus does not have is no reason to tell of others. The number of an order is no hash.
    assert!(commits_told(&store, "What did fedcba9 do to the clerk who connects?").is_empty());
    let told = commits_told(&store, "Order 10002345 is lost when the clerk connects");
    assert_eq!(told.len(), 2, "{told:?}");

    // Who asks for it gets it first too.
    let asked = RecallOptions {
        admit_recent_only: true,
        ..pack_options()
    };
    let found = recall(&store, "What did #112 change?", &asked, None).unwrap();
    assert_eq!(found.items[0].memory.key, "commit:0124fcc5d55f", "{}", found.text);
    assert!(found.items.len() > 3, "{}", found.text);
}

#[test]
fn a_request_is_told_of_two_commits_at_most_and_of_none_that_changed_a_lot() {
    let (_dir, _root, store) = mass_repo(30);
    let files: Vec<String> = (0..21).map(|i| format!("svc_alpha/file_{i:03}.py")).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    // The graph has none of these.
    let pictures: Vec<String> = (0..201).map(|i| format!("docs/handler_{i:03}.png")).collect();
    let pictures: Vec<&str> = pictures.iter().map(String::as_str).collect();
    let request = "handler_000 must return twice the value";

    for (sha, files) in [
        ("aaaaaaa000001", &files[..]),
        ("9999999000001", &pictures[..21]),
        ("8888888000001", &pictures[..]),
    ] {
        ingest_commits(&store, &[commit(sha, "Handler returns twice the value", files)], T0).unwrap();
        assert!(
            commits_told(&store, request).is_empty(),
            "it changed {} files",
            files.len()
        );
        assert_eq!(
            commits_told(&store, &format!("Revert {}", &sha[..7])),
            [&sha[..7]],
            "it is named"
        );
    }
    ingest_commits(&store, &[commit("bbbbbbb000002", "Handlers", &files[..20])], T0).unwrap();
    assert_eq!(commits_told(&store, request), ["bbbbbbb"]);

    let small = ["ccccccc000003", "ddddddd000004", "eeeeeee000005"];
    let small = small.map(|sha| commit(sha, &format!("Handler of {sha}"), &files[..1]));
    ingest_commits(&store, &small, T0).unwrap();
    let told = commits_told(&store, request);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(
        !told.contains(&"bbbbbbb".to_string()),
        "the ones about one file are closer: {told:?}"
    );
}

#[test]
fn a_query_that_matches_nothing_recalls_nothing_unless_recency_is_admitted() {
    let (_dir, store) = indexed();
    let (commits, _) = commit_corpus(&store);
    assert_eq!(store.memory_counts().unwrap(), (13, 0));
    let junk = "zzzzqq nonexistentword";

    let floor = recall(&store, junk, &pack_options(), None).unwrap();
    assert!(floor.items.is_empty() && floor.text.is_empty(), "{}", floor.text);
    assert_eq!((floor.tokens, floor.omitted), (0, 0));
    assert!(floor.recency_only >= 8, "{}", floor.recency_only);

    let explicit = recall(
        &store,
        junk,
        &RecallOptions {
            admit_recent_only: true,
            ..pack_options()
        },
        None,
    )
    .unwrap();
    // The old behaviour: the newest eight facts, newest first.
    let golden: Vec<String> = commits.iter().rev().take(8).cloned().collect();
    assert_eq!(ids(&explicit), golden);
    assert!(explicit.tokens > 0 && explicit.tokens == count(&explicit.text));
    assert_eq!(
        explicit.recency_only, floor.recency_only,
        "the counter is filled in both modes"
    );
}

#[test]
fn a_matching_query_admits_only_the_hit_and_counts_what_it_withheld() {
    let (_dir, store) = indexed();
    let (_, convention) = commit_corpus(&store);
    let opts = RecallOptions {
        limit: 20,
        ..pack_options()
    };
    let found = recall(&store, "thin handlers", &opts, None).unwrap();
    assert_eq!(ids(&found), vec![convention.clone()], "{}", found.text);
    // The recent arm saw all 13 facts; 12 of them are not the hit.
    assert_eq!(found.recency_only, 12);

    let explicit = recall(
        &store,
        "thin handlers",
        &RecallOptions {
            admit_recent_only: true,
            ..opts
        },
        None,
    )
    .unwrap();
    assert_eq!(explicit.items[0].memory.id, convention, "the hit is still first");
    assert_eq!(explicit.items.len(), 13, "explicit recall also lists the recent facts");
    assert_eq!(explicit.recency_only, 12);
}

#[test]
fn recency_adds_rank_to_a_hit_but_never_admits_a_miss() {
    let (_dir, store) = indexed();
    let mut stored = Vec::new();
    // The older hit, then five facts that do not contain the query word, then the newest hit.
    let old = retain(
        &store,
        &fact("quokka retries use exponential backoff", memory_kind::DECISION, "", &[]),
        T0,
    )
    .unwrap()
    .id;
    for i in 0..5 {
        stored.push(
            retain(
                &store,
                &fact(
                    &format!("Commit {i} changed file_{i}.py"),
                    memory_kind::EXPERIENCE,
                    "",
                    &[],
                ),
                T0 + 10 + i,
            )
            .unwrap()
            .id,
        );
    }
    let new = retain(
        &store,
        &fact(
            "quokka timeouts are logged with context",
            memory_kind::DECISION,
            "",
            &[],
        ),
        T0 + 100,
    )
    .unwrap()
    .id;
    // limit 3: the recent arm returns the newest hit and two commits, not the older hit.
    let opts = RecallOptions {
        limit: 3,
        ..pack_options()
    };
    let floor = recall(&store, "quokka", &opts, None).unwrap();
    assert_eq!(
        ids(&floor),
        vec![new.clone(), old.clone()],
        "the hit that is also recent ranks first"
    );
    assert_eq!(floor.recency_only, 2, "two commits came only from the recent arm");

    let explicit = recall(
        &store,
        "quokka",
        &RecallOptions {
            admit_recent_only: true,
            ..opts
        },
        None,
    )
    .unwrap();
    let order = ids(&explicit);
    assert_eq!(order.len(), 4);
    assert_eq!(&order[..2], &[new, old], "no zero-hit fact above a hit");
    assert!(order[2..].iter().all(|id| stored.contains(id)));
}

#[test]
fn the_best_admitted_fact_is_forced_and_filters_still_apply() {
    let (_dir, store) = indexed();
    let (_, convention) = commit_corpus(&store);
    let tiny = |admit: bool| RecallOptions {
        budget: 1,
        admit_recent_only: admit,
        ..pack_options()
    };
    let hits = recall(&store, "Commit changed", &tiny(false), None).unwrap();
    assert_eq!(hits.items.len(), 1, "the best matching fact is forced past the budget");
    assert!(hits.omitted > 0);
    assert_eq!(recall(&store, "zzzzqq", &tiny(true), None).unwrap().items.len(), 1);
    let none = recall(&store, "zzzzqq", &tiny(false), None).unwrap();
    assert!(none.items.is_empty() && none.omitted == 0, "no hit, nothing to force");

    // Kind and tag filters.
    let by_kind = recall(
        &store,
        "thin handlers",
        &RecallOptions {
            kinds: vec![memory_kind::EXPERIENCE.to_string()],
            ..pack_options()
        },
        None,
    )
    .unwrap();
    assert!(
        by_kind.items.is_empty(),
        "the only hit is filtered out; the commits are not admitted"
    );
    let by_tag = recall(
        &store,
        "thin handlers",
        &RecallOptions {
            tags: vec!["convention".to_string()],
            ..pack_options()
        },
        None,
    )
    .unwrap();
    assert_eq!(ids(&by_tag), vec![convention]);
    let unknown = recall(
        &store,
        "thin handlers",
        &RecallOptions {
            tags: vec!["no-such-tag".to_string()],
            admit_recent_only: true,
            ..pack_options()
        },
        None,
    )
    .unwrap();
    assert!(unknown.items.is_empty() && unknown.text.is_empty());
}

#[test]
fn the_floor_is_deterministic() {
    let (_dir, store) = indexed();
    commit_corpus(&store);
    // Equal facts rank equally: ties break by id.
    for query in ["Commit changed file", "zzzzqq"] {
        for admit in [false, true] {
            let opts = RecallOptions {
                admit_recent_only: admit,
                ..pack_options()
            };
            let a = recall(&store, query, &opts, None).unwrap();
            let b = recall(&store, query, &opts, None).unwrap();
            assert_eq!(a.text, b.text, "{query:?} admit={admit}");
            assert_eq!(a.text.as_bytes(), b.text.as_bytes());
        }
    }
    let found = recall(&store, "Commit changed file", &pack_options(), None).unwrap();
    for pair in found.items.windows(2) {
        assert!(
            pair[0].score > pair[1].score || pair[0].memory.id < pair[1].memory.id,
            "equal scores are ordered by id"
        );
    }
}

// ---- mass commits: no links for huge commits, no admission by the query arms -----

/// A git repository of `n` generated files under `svc_alpha/`, committed in one
/// commit, and a store with the files indexed. File `i` defines `handler_{i:03}`.
fn mass_repo(n: usize) -> (tempfile::TempDir, std::path::PathBuf, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("svc_alpha")).unwrap();
    git(&root, &["init", "-q"]);
    for i in 0..n {
        std::fs::write(
            root.join(format!("svc_alpha/file_{i:03}.py")),
            format!("def handler_{i:03}(x):\n    return x\n"),
        )
        .unwrap();
    }
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "Initial import"]);
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, root, store)
}

fn file_ids(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|i| file_id(&format!("svc_alpha/file_{i:03}.py"))).collect()
}

/// A fact stored the way the code before the mass-commit change stored a commit:
/// straight through `put_memory`, linked to every file given.
fn put_linked(store: &Store, key: &str, text: &str, links: Vec<String>, valid_at: i64) -> String {
    let id = argus_core::stable_id(&["memory", key]);
    store
        .put_memory(&argus_core::MemoryRec {
            id: id.clone(),
            kind: memory_kind::EXPERIENCE.to_string(),
            text: text.to_string(),
            key: key.to_string(),
            tags: vec!["commit".to_string()],
            source: "test".to_string(),
            created_at: valid_at,
            valid_at,
            invalid_at: 0,
            expired_at: 0,
            proof_count: 1,
            links,
        })
        .unwrap();
    id
}

#[test]
fn a_mass_commit_is_stored_without_links_and_a_small_one_keeps_all_of_them() {
    let (_dir, root, store) = mass_repo(250);
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 1);
    let mass = store.recent_memories(None, &["mass-commit".to_string()], 5).unwrap();
    assert_eq!(mass.len(), 1);
    assert!(mass[0].links.is_empty(), "{} links", mass[0].links.len());
    assert!(mass[0].tags.contains(&"commit".to_string()), "{:?}", mass[0].tags);
    assert!(
        mass[0].text.starts_with("Commit ") && mass[0].text.ends_with("and 242 more)"),
        "{}",
        mass[0].text
    );
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 0, "idempotent");

    // The boundary: exactly MASS_FILES files keeps its links, one more loses them.
    assert_eq!(MASS_FILES, 200);
    let paths = |n: usize| (0..n).map(|i| format!("svc_alpha/file_{i:03}.py")).collect::<Vec<_>>();
    let at = |sha: &str, n: usize| Commit {
        sha: sha.into(),
        time: T0,
        subject: "Touch files".into(),
        files: paths(n),
        merge: false,
    };
    assert_eq!(ingest_commits(&store, &[at("aaaa00000001", 200)], T0).unwrap(), 1);
    assert_eq!(ingest_commits(&store, &[at("bbbb00000002", 201)], T0).unwrap(), 1);
    let kept = store.memories_by_key(&commit_key("aaaa00000001")).unwrap();
    let dropped = store.memories_by_key(&commit_key("bbbb00000002")).unwrap();
    assert_eq!((kept[0].links.len(), dropped[0].links.len()), (200, 0));
    assert!(!kept[0].tags.contains(&"mass-commit".to_string()));
    assert_eq!(dropped[0].tags, vec!["commit".to_string(), "mass-commit".to_string()]);

    // A merge that is also a mass commit: tags in the fixed order.
    let merge = Commit {
        merge: true,
        ..at("cccc00000003", 250)
    };
    ingest_commits(&store, &[merge], T0).unwrap();
    let merged = store.memories_by_key(&commit_key("cccc00000003")).unwrap();
    assert_eq!(
        merged[0].tags,
        vec!["commit".to_string(), "merge".to_string(), "mass-commit".to_string()]
    );
}

#[test]
fn a_twelve_file_commit_keeps_twelve_links() {
    let (_dir, root, store) = mass_repo(12);
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 1);
    let facts = store.recent_memories(None, &["commit".to_string()], 5).unwrap();
    assert_eq!(facts[0].links.len(), 12);
    assert!(!facts[0].tags.contains(&"mass-commit".to_string()));
    assert_eq!(ingest_repo_history(&store, &root, T0).unwrap(), 0);
}

#[test]
fn a_fact_linked_to_every_file_is_never_admitted_by_a_query_arm() {
    let (_dir, root, store) = mass_repo(210);
    // One more file, with a name no other file has, for the mass fact to mention.
    std::fs::write(
        root.join("svc_alpha/zebra_ledger.py"),
        "def zebra_ledger(x):\n    return x\n",
    )
    .unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    let mut every_file = file_ids(0..210);
    every_file.push(file_id("svc_alpha/zebra_ledger.py"));
    // Legacy data: stored through the pre-change path, 210 links, no migration.
    let m = put_linked(
        &store,
        "commit:legacy0001",
        "Commit legacy1 on 2026-11-12: Initial import (changed svc_alpha/file_000.py and 209 more)",
        every_file,
        T0,
    );
    let stored = store.get_memories(std::slice::from_ref(&m)).unwrap();
    assert_eq!(stored[0].links.len(), 211, "the row keeps all its links");
    let s = put_linked(
        &store,
        "decision:handler17",
        "Marmot retries wrap the seventeenth handler",
        file_ids(17..18),
        T0 - DAY,
    );

    let opts = RecallOptions {
        now: T0,
        limit: 8,
        ..RecallOptions::default()
    };
    let found = recall(&store, "handler_017 should retry", &opts, None).unwrap();
    assert_eq!(ids(&found), vec![s.clone()], "{}", found.text);
    assert!(found.mass_skipped >= 1, "{}", found.mass_skipped);
    assert_eq!(found.recency_only, 1, "the mass fact is still listed by the recent arm");

    // Neither the keyword arm (the names of the 211 linked files are in its text
    // index) nor the entity arm (a seed it is linked to) admits it.
    let by_signal = recall(&store, "zebra_ledger", &opts, None).unwrap();
    assert!(by_signal.items.is_empty(), "{}", by_signal.text);
    assert!(by_signal.mass_skipped >= 1);

    // Explicit recall keeps the old behaviour: the recent arm may return it.
    let explicit = recall(
        &store,
        "handler_017 should retry",
        &RecallOptions {
            admit_recent_only: true,
            ..opts.clone()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        ids(&explicit),
        vec![s, m],
        "the hit first, then the recent mass commit, as before"
    );
    assert!(explicit.mass_skipped >= 1);
}

#[test]
fn the_entity_arm_prefers_the_fact_about_fewer_things() {
    let (_dir, _root, store) = mass_repo(60);
    let query = "handler_001 handler_002";
    // Both facts share the two seed files; the tie is decided by their link counts.
    let a = put_linked(
        &store,
        "k:a",
        "Alpha note about two files",
        file_ids(1..3),
        T0 - 5 * DAY,
    );
    let mut broad = Vec::new();
    for i in 0..3 {
        broad.push(put_linked(
            &store,
            &format!("k:b{i}"),
            &format!("Bravo note {i} about forty files"),
            file_ids(1..41),
            T0 - i,
        ));
    }
    let opts = RecallOptions {
        now: T0,
        limit: 8,
        ..RecallOptions::default()
    };
    let found = recall(&store, query, &opts, None).unwrap();
    assert_eq!(found.items.len(), 4, "{}", found.text);
    assert_eq!(found.mass_skipped, 0, "forty links is not a mass fact");
    for _ in 0..5 {
        let again = recall(&store, query, &opts, None).unwrap();
        assert_eq!(again.text.as_bytes(), found.text.as_bytes());
    }

    // With room for two facts per arm, the store alone would hand the entity arm
    // the two newest broad facts; the wider fetch lets the narrow one in.
    let narrow = recall(&store, query, &RecallOptions { limit: 1, ..opts }, None).unwrap();
    assert!(ids(&narrow).contains(&a), "{}", narrow.text);
}

// ---- review fixes ------------------------------------------------------------

#[test]
fn facts_the_guard_keeps_apart_get_their_own_ids_even_in_the_same_second() {
    let (_dir, store) = indexed();
    // Same kind, same second, texts that normalize alike but differ in case.
    for (key, a, b) in [
        (
            "",
            "TLS 1.3 is required for the public gateway listener port",
            "tls 1.3 is required for the public gateway listener port",
        ),
        ("", "fooBar helper", "foobar helper"),
        (
            "tls",
            "TLS 1.3 is required for the public listener port of the gateway",
            "tls 1.3 is required for the public listener port of the gateway",
        ),
    ] {
        let first = retain(&store, &fact(a, memory_kind::WORLD, key, &[]), T0).unwrap();
        let second = retain(&store, &fact(b, memory_kind::WORLD, key, &[]), T0).unwrap();
        assert_ne!(first.id, second.id, "{a:?} against {b:?}");
        assert_ne!(second.outcome, Outcome::Repeated);
        let rows = store.get_memories(&[first.id.clone(), second.id.clone()]).unwrap();
        assert_eq!(rows.len(), 2, "both facts exist: {a:?}");
        assert!(rows.iter().any(|m| m.text == a), "the first text was not overwritten");
        assert!(rows.iter().any(|m| m.text == b));
        if key.is_empty() {
            assert!(rows.iter().all(|m| m.expired_at == 0));
        } else {
            let old = rows.iter().find(|m| m.id == first.id).unwrap();
            assert_eq!(
                (old.invalid_at, old.expired_at),
                (T0 + 1, T0),
                "superseded, not rewritten"
            );
            assert_eq!(second.outcome, Outcome::Superseded(vec![first.id.clone()]));
        }
    }
    // The same exact text in the same second is still one fact.
    let t = "Retries use jittered backoff in the gateway client";
    let x = retain(&store, &fact(t, memory_kind::WORLD, "", &[]), T0).unwrap();
    let y = retain(&store, &fact(t, memory_kind::WORLD, "", &[]), T0).unwrap();
    assert_eq!((y.outcome, y.id.as_str()), (Outcome::Repeated, x.id.as_str()));
}

#[test]
fn mass_facts_do_not_take_the_keyword_slots_of_real_hits() {
    let (_dir, root, store) = mass_repo(210);
    std::fs::write(root.join("svc_alpha/extra.py"), "def extra(x):\n    return x\n").unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    // Ten legacy mass facts that match the query many times over, then one real fact.
    for i in 0..10 {
        put_linked(
            &store,
            &format!("commit:legacy{i:04}"),
            &format!("marmot marmot marmot marmot marmot marmot import {i}"),
            file_ids(0..210),
            T0 - i,
        );
    }
    let real = put_linked(
        &store,
        "decision:marmot",
        "The sanctuary feeds each marmot twice a day",
        file_ids(3..4),
        T0 - DAY,
    );
    let found = recall(
        &store,
        "marmot",
        &RecallOptions {
            now: T0,
            limit: 2,
            ..RecallOptions::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(ids(&found), vec![real], "{}", found.text);
    assert_eq!(found.mass_skipped, 10);
}

struct Constant;
impl Embedder for Constant {
    fn name(&self) -> &str {
        "constant-1"
    }
    fn embed(&self, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|_| vec![1.0]).collect())
    }
}

#[test]
fn the_vector_arm_never_returns_a_mass_fact() {
    let (_dir, _root, store) = mass_repo(210);
    let mass = put_linked(
        &store,
        "commit:legacy0001",
        "Initial import of everything",
        file_ids(0..210),
        T0,
    );
    let real = put_linked(
        &store,
        "decision:plain",
        "Sanctuary opening hours are fixed",
        file_ids(3..4),
        T0 - DAY,
    );
    store
        .set_embeddings(
            argus_core::VectorTable::Memory,
            &[(mass.clone(), vec![1.0]), (real.clone(), vec![1.0])],
        )
        .unwrap();
    let opts = RecallOptions {
        now: T0,
        limit: 8,
        ..RecallOptions::default()
    };
    // No keyword or entity hit: only the vector arm admits anything.
    let found = recall(&store, "zzzzqq", &opts, Some(&Constant)).unwrap();
    assert_eq!(ids(&found), vec![real], "{}", found.text);
    assert_eq!(found.mass_skipped, 1);
}

#[test]
fn a_project_learns_what_one_of_its_checkouts_knows() {
    let (_dirs, main) = indexed();
    let (_dir, branch) = indexed();
    let keep = |store: &Store, text: &str, key: &str, at: i64| {
        let input = fact(text, memory_kind::DECISION, key, &[]);
        retain(store, &input, at).unwrap().id
    };
    let current = |store: &Store| -> Vec<String> {
        let facts = store.recent_memories(None, &[], 100).unwrap();
        facts.into_iter().map(|fact| fact.id).collect()
    };
    let tell = |from: &Store, to: &Store| learn(to, &facts_to_share(from).unwrap(), T0 + DAY).unwrap();

    let old = keep(&main, "Orders are checked in the gateway", "orders.check", T0);
    let same = keep(&main, "Retry the payment webhook three times", "", T0);
    assert_eq!(tell(&main, &branch), 2);
    assert_eq!(tell(&main, &branch), 0, "once");
    // The branch knows better, and something more.
    let new = keep(&branch, "create_order checks what it gets", "orders.check", T0 + 60);
    let more = keep(&branch, "Queue names are in kebab case", "", T0 + 60);
    assert_eq!(tell(&main, &branch), 0, "what was replaced does not come back");
    assert_eq!(tell(&branch, &main), 2);
    let mut known = current(&main);
    known.sort();
    let mut all = [same, new.clone(), more];
    all.sort();
    assert_eq!(known, all);
    let replaced = &main.get_memories(&[old]).unwrap()[0];
    assert_eq!((replaced.invalid_at, replaced.expired_at), (T0 + 60, T0 + DAY));
    let learned = &main.get_memories(&[new]).unwrap()[0];
    let handler = main.find("orders_api.routes.create_order").unwrap()[0].id.clone();
    assert!(learned.links.contains(&handler), "{:?}", learned.links);

    // Found out twice, in almost the same words: it is told once.
    keep(&main, "Refunds need a second person.", "", T0 + 90);
    keep(&branch, "Refunds need a second  person", "", T0 + 95);
    assert_eq!((tell(&main, &branch), tell(&branch, &main)), (0, 0));
    // Two of one second, with one key: every checkout ends with the same one.
    keep(&main, "Invoices are numbered per year", "invoices", T0 + 99);
    keep(&branch, "Invoices carry the shop's prefix", "invoices", T0 + 99);
    assert_eq!(tell(&main, &branch) + tell(&branch, &main), 1);
    let kept = |store: &Store| store.memories_by_key("invoices").unwrap().remove(0).id;
    assert_eq!(kept(&main), kept(&branch));
}

#[test]
fn a_fact_that_replaces_one_of_the_same_second_is_the_newer_one_in_every_checkout() {
    let (_dirs, main) = indexed();
    let (_dir, branch) = indexed();
    // More than one queue: an id is above another one by chance.
    for queue in ["mail", "orders", "refunds", "reports", "search", "stock"] {
        let limit = format!("The {queue} queue holds ten jobs at once");
        for text in [&limit, "Nobody needs a limit there any more", &limit] {
            retain(&main, &fact(text, memory_kind::DECISION, queue, &[]), T0).unwrap();
            learn(&branch, &facts_to_share(&main).unwrap(), T0).unwrap();
        }
        for store in [&main, &branch] {
            let known: Vec<String> = store
                .memories_by_key(queue)
                .unwrap()
                .into_iter()
                .map(|f| f.text)
                .collect();
            assert_eq!(known, [limit.as_str()]);
        }
    }
}
