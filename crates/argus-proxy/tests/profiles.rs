//! What a recorded profile says in a conversation: to which messages, once, in
//! whose room, and that nothing else changes.
use argus_core::names::CONTEXT_OPEN_TAGS;
use argus_proxy::notes::Trial;
use argus_proxy::profiles::{Import, Profiles, Shelf, Why, MOST_TOKENS};
use argus_proxy::responses::transform;
use argus_proxy::rules::{Mode, RuleModes};
use argus_proxy::session::{Graph, Options, Session};
use argus_retrieve::{budget::count, index_repo, IndexOptions};
use argus_store::Store;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

const DAY: i64 = 86_400_000;

/// The fixture repository with its graph, and what is imported for it.
struct Shop {
    dir: tempfile::TempDir,
    root: PathBuf,
    graph: Store,
    usage: Store,
    profiles: Profiles,
}

fn shop() -> Shop {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot");
    copy_dir(&fixture, &root);
    let graph = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&graph, &root, &IndexOptions::default()).unwrap();
    let usage = Store::open(&dir.path().join("usage.lbug")).unwrap();
    let profiles = Profiles::open(&usage);
    Shop {
        dir,
        root,
        graph,
        usage,
        profiles,
    }
}

fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap().as_millis() as i64
}

/// 300 samples: most of the time in `insert_order`, the rest in `create_order`.
const STACKS: &str = "create_order (@/orders_api/routes.py:13);insert_order (@/orders_api/repo.py:16) 240\ncreate_order (@/orders_api/routes.py:14) 60\n";

impl Shop {
    /// Import these stacks, in which `@` stands for the folder.
    fn import(&self, title: &str, stacks: &str) {
        let file = self.dir.path().join(format!("{title}.folded"));
        std::fs::write(&file, stacks.replace('@', &self.root.to_string_lossy())).unwrap();
        let from = Import {
            file: &file,
            title: Some(title),
            root: &self.root,
            service_depth: IndexOptions::default().service_depth,
            now: now(),
        };
        self.profiles.import(&self.usage, "shop", &from).unwrap();
    }

    fn graph(&self) -> Graph<'_> {
        Graph {
            store: &self.graph,
            root: &self.root,
        }
    }

    fn options(&self, profile_notes: Trial) -> Options {
        Options {
            profile_notes,
            profiles: Shelf {
                kept: self.profiles.of("shop"),
                now: now(),
                // These tests share the machine: a slow read must not change a pack.
                time: Duration::from_secs(60),
            },
            working_map: Trial::Off,
            rules: RuleModes::all(Mode::Off),
            ..Options::default()
        }
    }

    fn start(&self) -> Vec<Value> {
        let cwd = self.root.display();
        vec![message(&format!(
            "<environment_context>\n  <cwd>{cwd}</cwd>\n</environment_context>"
        ))]
    }
}

fn message(text: &str) -> Value {
    json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] })
}

fn answered(text: &str) -> Value {
    json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] })
}

fn summary() -> Value {
    message("Another language model started to solve this problem and produced a summary of its thinking process. Here is the summary:\nHalf done.")
}

/// The items that go out for these.
fn turn(session: &mut Session, graph: Option<&Graph>, items: &[Value], opts: &Options) -> Vec<Value> {
    let mut body = json!({ "input": items, "tools": [{ "type": "function", "name": "exec_command" }] });
    transform(&mut body, session, graph, opts);
    body["input"].as_array().unwrap().clone()
}

/// The packs among the items.
fn packs(items: &[Value]) -> Vec<&str> {
    let texts = items.iter().filter_map(|i| i["content"][0]["text"].as_str());
    texts
        .filter(|t| CONTEXT_OPEN_TAGS.iter().any(|tag| t.starts_with(tag)))
        .collect()
}

const SAYS: &str = "## Measured: where the time goes";
/// About speed, and about nothing of the code by name.
const SLOW: &str = "this is far too slow, make it faster";
/// About speed, and about a function.
const SLOW_ORDER: &str = "create_order is far too slow, make it faster";

/// What the profiles counted, without the times: asked, sent, its tokens,
/// not sent, its tokens, and the reasons for silence.
fn counted(session: &Session) -> Value {
    let notes = &session.saved.profile_notes;
    assert!(notes.slowest_microseconds <= notes.microseconds);
    json!([
        notes.asked,
        notes.added,
        notes.tokens,
        notes.would_add,
        notes.tokens_would_add,
        notes.silent
    ])
}

#[test]
fn a_message_about_speed_alone_gets_the_text_and_no_more() {
    let shop = shop();
    shop.import("the import", STACKS);
    let mut items = shop.start();
    items.push(message(SLOW));
    let mut session = Session::default();
    let opts = shop.options(Trial::On);
    let sent = turn(&mut session, Some(&shop.graph()), &items, &opts);
    assert_eq!((sent.len(), &sent[..2]), (3, &items[..]));
    let text = opts.profiles.measured(&shop.graph()).unwrap().text;
    let pack = packs(&sent)[0];
    assert!(pack.contains(&text) && text.contains(SAYS), "{pack}");
    assert!(
        text.contains("insert_order") && text.contains("orders_api/repo.py"),
        "{text}"
    );
    assert!(!pack.contains("## Start here"), "the message names no code: {pack}");
    assert!(count(&text) <= MOST_TOKENS);
    assert_eq!(counted(&session), json!([1, 1, count(&text), 0, 0, {}]));
    // The whole of it counts as what Argus added.
    assert_eq!(
        (session.saved.contexts_added, session.saved.context_tokens),
        (1, count(pack))
    );
    // Its files are known to be of interest, like those of any pack.
    let ledger = serde_json::to_value(session.ledger()).unwrap();
    let stored = ledger["pack_texts"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    assert_eq!(stored["files"], json!(["orders_api/repo.py", "orders_api/routes.py"]));
}

#[test]
fn inside_a_pack_the_text_takes_its_room_from_the_rest() {
    let shop = shop();
    shop.import("the import", STACKS);
    let mut items = shop.start();
    items.push(message(SLOW_ORDER));
    let pack_of = |notes: Trial, budget: usize| {
        let opts = Options {
            pack_conversation_budget: budget,
            ..shop.options(notes)
        };
        let mut session = Session::default();
        let sent = turn(&mut session, Some(&shop.graph()), &items, &opts);
        assert_eq!(packs(&sent).len(), 1, "one pack and no second one");
        packs(&sent)[0].to_string()
    };
    let text = shop.options(Trial::On).profiles.measured(&shop.graph()).unwrap().text;
    let (with, without) = (pack_of(Trial::On, 8000), pack_of(Trial::Off, 8000));
    assert!(with.contains(&text) && with.contains("## Start here"), "{with}");
    assert!(with.find(SAYS) < with.find("## Start here"), "{with}");
    assert!(!without.contains(SAYS));
    // However little the conversation has left, it is not more with the text.
    for budget in [900, 1200, 2000] {
        let pack = pack_of(Trial::On, budget);
        assert!(pack.contains(&text), "{budget}: {pack}");
        assert!(count(&pack) <= budget, "{} of {budget}", count(&pack));
    }
}

#[test]
fn counted_only_the_request_is_the_one_without_the_feature() {
    let shop = shop();
    shop.import("the import", STACKS);
    let graph = shop.graph();
    for typed in [SLOW, SLOW_ORDER] {
        let mut items = shop.start();
        items.push(message(typed));
        let (mut off, mut shadow) = (Session::default(), Session::default());
        let opts = [shop.options(Trial::Off), shop.options(Trial::Shadow)];
        for _ in 0..2 {
            let expected = turn(&mut off, Some(&graph), &items, &opts[0]);
            assert_eq!(turn(&mut shadow, Some(&graph), &items, &opts[1]), expected);
            assert!(!format!("{expected:?}").contains(SAYS));
            items.extend([answered("Looked at it."), message("and why is it so slow?")]);
        }
        let tokens = count(&opts[1].profiles.measured(&graph).unwrap().text);
        assert_eq!(counted(&off), json!([0, 0, 0, 0, 0, {}]));
        // The second message would not have got it again.
        assert_eq!(counted(&shadow), json!([2, 0, 0, 1, tokens, { "said_before": 1 }]));
        // Nor after a restart of the daemon, which keeps the ledger.
        let mut restarted = Session::default();
        restarted.restore(shadow.ledger().clone());
        items.extend([answered("And again."), message("still too slow, speed it up")]);
        turn(&mut restarted, Some(&graph), &items, &opts[1]);
        assert_eq!(counted(&restarted), json!([1, 0, 0, 0, 0, { "said_before": 1 }]));
        // Nothing else is counted or kept differently.
        let mut ledger = shadow.ledger().clone();
        assert_eq!(std::mem::take(&mut ledger.shadow_profiles).len(), 1);
        assert_eq!(&ledger, off.ledger());
        shadow.saved.profile_notes = off.saved.profile_notes.clone();
        // Both look at the tables as often; how long that takes is never the same.
        let looks = |s: &Session| (s.saved.behind.tables.looks, s.saved.behind.tables.found);
        assert_eq!(looks(&shadow), looks(&off));
        shadow.saved.behind = off.saved.behind.clone();
        assert_eq!(shadow.saved, off.saved);
    }
}

#[test]
fn what_was_sent_is_sent_again_whatever_happened_since() {
    let shop = shop();
    shop.import("the import", STACKS);
    for typed in [SLOW, SLOW_ORDER] {
        let mut items = shop.start();
        items.push(message(typed));
        let mut session = Session::default();
        let first = turn(&mut session, Some(&shop.graph()), &items, &shop.options(Trial::On));
        assert!(packs(&first)[0].contains(SAYS));
        // Restarted, the profiles deleted, the feature off, the code changed,
        // and then without a graph.
        let mut after = Session::default();
        after.restore(serde_json::from_value(serde_json::to_value(session.ledger()).unwrap()).unwrap());
        let mut opts = shop.options(Trial::Off);
        opts.profiles.kept = Arc::default();
        let file = shop.root.join("orders_api/repo.py");
        let code = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, code.replace("customer_id", "customer")).unwrap();
        for (session, graph) in [(&mut session, Some(shop.graph())), (&mut after, None)] {
            assert_eq!(turn(session, graph.as_ref(), &items, &opts), first);
            items.push(answered("Looked at it."));
            let next = turn(session, graph.as_ref(), &items, &opts);
            assert_eq!((&next[..first.len()], next.len()), (&first[..], first.len() + 1));
            items.pop();
        }
        // A restart does not count it again.
        assert_eq!(counted(&after), json!([0, 0, 0, 0, 0, {}]));
        std::fs::write(&file, code).unwrap();
    }
}

#[test]
fn it_is_said_once_and_again_when_the_history_lost_it() {
    let shop = shop();
    shop.import("the import", STACKS);
    let (graph, opts) = (shop.graph(), shop.options(Trial::On));
    let mut session = Session::default();
    let mut items = shop.start();
    items.push(message(SLOW));
    turn(&mut session, Some(&graph), &items, &opts);
    items.extend([answered("Looked at it."), message("it is still slow")]);
    let sent = turn(&mut session, Some(&graph), &items, &opts);
    assert_eq!(packs(&sent).len(), 1);
    assert_eq!(counted(&session)[5], json!({ "said_before": 1 }));
    // A compaction took the pack out.
    let mut items = shop.start();
    items.extend([summary(), message("the import is slow again")]);
    let sent = turn(&mut session, Some(&graph), &items, &opts);
    assert_eq!(packs(&sent).len(), 1);
    assert!(packs(&sent)[0].contains(SAYS));
    assert_eq!(counted(&session)[1], 2);
}

#[test]
fn without_anything_certain_to_say_the_request_stays_as_it_is() {
    let shop = shop();
    let graph = shop.graph();
    let mut items = shop.start();
    items.push(message(SLOW));
    let silent = |opts: &Options, items: &[Value], reason: &str| {
        let mut session = Session::default();
        assert_eq!(turn(&mut session, Some(&graph), items, opts), items, "{reason}");
        let mut reasons = serde_json::Map::new();
        reasons.insert(reason.to_string(), json!(1));
        assert_eq!(counted(&session), json!([1, 0, 0, 0, 0, reasons]));
    };
    silent(&shop.options(Trial::On), &items, "no_profile");

    shop.import("a short one", &STACKS.replace("240", "139"));
    silent(&shop.options(Trial::On), &items, "few_samples");

    shop.import("the import", STACKS);
    let mut opts = shop.options(Trial::On);
    opts.profiles.now += 30 * DAY - 60_000;
    assert!(opts.profiles.measured(&graph).is_ok(), "30 days are not too many");
    opts.profiles.now += DAY;
    silent(&opts, &items, "too_old");

    let mut opts = shop.options(Trial::On);
    opts.profiles.time = Duration::ZERO;
    silent(&opts, &items, "slow");

    let mut opts = shop.options(Trial::On);
    opts.max_contexts = 0;
    silent(&opts, &items, "limit");
    let mut opts = shop.options(Trial::On);
    opts.pack_conversation_budget = 60;
    silent(&opts, &items, "no_room");

    // Not about speed: not even looked at.
    let mut other = shop.start();
    other.push(message("please help me"));
    let mut session = Session::default();
    assert_eq!(
        turn(&mut session, Some(&graph), &other, &shop.options(Trial::On)),
        other
    );
    // No packs at all, or no graph.
    let opts = Options {
        inject_context: false,
        ..shop.options(Trial::On)
    };
    assert_eq!(turn(&mut session, Some(&graph), &items, &opts), items);
    assert_eq!(
        turn(&mut Session::default(), None, &items, &shop.options(Trial::On)),
        items
    );
    assert_eq!(counted(&session), json!([0, 0, 0, 0, 0, {}]));

    // The function with 80% of the time is another one now.
    let file = shop.root.join("orders_api/repo.py");
    let code = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, code.replace("RETURNING id", "RETURNING order_id")).unwrap();
    silent(&shop.options(Trial::On), &items, "changed");
    // Only the one with the rest is: the profile still holds.
    std::fs::write(&file, code).unwrap();
    let file = shop.root.join("orders_api/routes.py");
    let code = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, code.replace("{\"id\": order_id}", "{\"order\": order_id}")).unwrap();
    let sent = turn(&mut Session::default(), Some(&graph), &items, &shop.options(Trial::On));
    assert!(packs(&sent)[0].contains(SAYS), "{sent:?}");
}

#[test]
fn an_older_message_is_not_looked_at() {
    let shop = shop();
    shop.import("the import", STACKS);
    let mut items = shop.start();
    items.extend([message(SLOW), answered("Done."), message("thanks")]);
    let mut session = Session::default();
    let sent = turn(&mut session, Some(&shop.graph()), &items, &shop.options(Trial::On));
    assert_eq!((sent, counted(&session)), (items, json!([0, 0, 0, 0, 0, {}])));
}

#[test]
fn the_newest_recording_that_still_holds_is_told() {
    let shop = shop();
    shop.import("older", STACKS);
    let older = shop.profiles.of("shop")[0].id.clone();
    let late = now() + 10 * DAY;
    let file = shop.dir.path().join("short.folded");
    std::fs::write(
        &file,
        STACKS.replace("240", "10").replace('@', &shop.root.to_string_lossy()),
    )
    .unwrap();
    let from = Import {
        file: &file,
        title: None,
        root: &shop.root,
        service_depth: IndexOptions::default().service_depth,
        now: late,
    };
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(late as u64))
        .unwrap();
    shop.profiles.import(&shop.usage, "shop", &from).unwrap();
    let opts = shop.options(Trial::On);
    assert_eq!((opts.profiles.kept.len(), opts.profiles.kept[1].id == older), (2, true));
    // The newest has too few samples.
    assert_eq!(opts.profiles.measured(&shop.graph()).unwrap().id, older);
    // Without time left the older one is not read any more.
    let mut opts = opts;
    opts.profiles.time = Duration::ZERO;
    assert_eq!(opts.profiles.measured(&shop.graph()), Err(Why::Slow));
}

#[test]
fn a_trial_tells_half_of_the_messages_and_counts_the_other_half() {
    let shop = shop();
    shop.import("the import", STACKS);
    let mut items = shop.start();
    items.push(message(SLOW));
    let mut told = 0;
    for i in 0..60 {
        let opts = Options {
            family: format!("conversation {i}"),
            ..shop.options(Trial::Trial)
        };
        let arm = |session: &mut Session| {
            let sent = turn(session, Some(&shop.graph()), &items, &opts);
            (packs(&sent).len() == 1, sent == items, counted(session))
        };
        let (with, untouched, notes) = arm(&mut Session::default());
        assert_eq!((with, untouched), (with, !with));
        assert_eq!(
            (&notes[1], &notes[3]),
            (&json!(u8::from(with)), &json!(u8::from(!with)))
        );
        // The same coin again, as for a copy of the conversation.
        assert_eq!(arm(&mut Session::default()).0, with);
        told += usize::from(with);
    }
    assert!((18..=42).contains(&told), "{told} of 60");
}

#[test]
fn a_held_out_conversation_is_counted_and_never_told() {
    let shop = shop();
    shop.import("the import", STACKS);
    let mut items = shop.start();
    items.push(message(SLOW));
    let opts = Options {
        holdout: true,
        ..shop.options(Trial::On)
    };
    let mut session = Session::default();
    assert_eq!(turn(&mut session, Some(&shop.graph()), &items, &opts), items);
    let tokens = count(&opts.profiles.measured(&shop.graph()).unwrap().text);
    assert_eq!(counted(&session), json!([1, 0, 0, 1, tokens, {}]));
    // The pack it would have been in is counted with the packs of the held-out.
    assert_eq!((session.saved.contexts_added, session.saved.contexts_would_add), (0, 1));
}

#[test]
fn a_refused_request_is_sent_again_without_it_and_counts_nothing() {
    let shop = shop();
    shop.import("the import", STACKS);
    for notes in [Trial::On, Trial::Shadow] {
        let mut items = shop.start();
        items.push(message(SLOW));
        let (graph, opts) = (shop.graph(), shop.options(notes));
        let mut session = Session::default();
        turn(&mut session, Some(&graph), &items, &opts);
        session.revert_new();
        assert_eq!(turn(&mut session, Some(&graph), &items, &opts), items);
        assert_eq!(counted(&session), json!([0, 0, 0, 0, 0, {}]));
        // The next message about speed is told, or counted, as the first.
        items.extend([answered("Looked at it."), message("it is still slow")]);
        let sent = turn(&mut session, Some(&graph), &items, &opts);
        assert_eq!(packs(&sent).len(), usize::from(notes == Trial::On));
        assert_eq!(counted(&session)[5], json!({}), "{notes:?}");
        assert_eq!(counted(&session)[0], 1);
    }
}
