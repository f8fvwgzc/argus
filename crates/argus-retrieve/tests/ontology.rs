//! The rules of the ontology on the mixed Python and TypeScript fixture, and
//! the check that refuses a derived fact whose premises do not hold.

use argus_core::{method, table_id, EdgeType, NodeLabel};
use argus_retrieve::ontology::{check, check_all, explore, Bounds, Certainty, Derived, Explored, Given, Rule, Stopped};
use argus_retrieve::*;
use argus_store::{GraphStore, Store};
use std::path::Path;

fn indexed() -> (tempfile::TempDir, Store) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot");
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

fn id(store: &Store, name: &str) -> String {
    let found = resolve_targets(store, name).unwrap();
    assert!(!found.is_empty(), "missing {name}");
    found[0].id.clone()
}

fn names(store: &Store, ids: impl Iterator<Item = String>) -> Vec<String> {
    let ids: Vec<String> = ids.collect();
    let nodes = store.nodes(&ids).unwrap();
    ids.iter()
        .map(|i| nodes.iter().find(|n| &n.id == i).unwrap().name.clone())
        .collect()
}

fn derive(store: &Store, rule: Rule, start: &str, given: Given) -> Explored {
    let found = explore(store, rule, &[id(store, start)], given, &Bounds::of(rule, None)).unwrap();
    for (f, verdict) in found.facts.iter().zip(check_all(&found.facts, store).unwrap()) {
        assert_eq!(verdict, Ok(()), "{f:?}");
    }
    found
}

#[test]
fn a_change_of_a_table_affects_its_readers_and_its_writers() {
    let (_dir, store) = indexed();
    let found = derive(&store, Rule::Affects, "orders", Given::From);
    let direct: Vec<String> = names(
        &store,
        found
            .facts
            .iter()
            .filter(|f| f.premises.len() == 1)
            .map(|f| f.to.clone()),
    );
    assert!(
        direct.contains(&"insert_order".to_string()) && direct.contains(&"find_order".to_string()),
        "{direct:?}"
    );
    // Step by step: the handlers behind them, and the service that calls those.
    let all = names(&store, found.facts.iter().map(|f| f.to.clone()));
    for far in [
        "create_order",
        "get_order",
        "POST /orders",
        "createOrder",
        "test_create_order",
    ] {
        assert!(all.contains(&far.to_string()), "{far} missing in {all:?}");
    }
    // Of a table only the first step goes to a writer: what `create_order`
    // writes elsewhere is not turned round.
    let certainty = |name: &str| {
        let i = all.iter().position(|n| n == name).unwrap();
        found.facts[i].certainty
    };
    assert_eq!(certainty("create_order"), Certainty::Certain);
    assert_eq!(
        certainty("createOrder"),
        Certainty::Maybe,
        "the request was matched by its URL"
    );
}

#[test]
fn a_test_covers_what_it_calls_through_calls() {
    let (_dir, store) = indexed();
    let found = derive(&store, Rule::Covers, "insert_order", Given::To);
    let tests: Vec<&Derived> = found
        .facts
        .iter()
        .filter(|f| store.nodes(std::slice::from_ref(&f.from)).unwrap()[0].is_test)
        .collect();
    assert_eq!(tests.len(), 1);
    let chain = tests[0];
    assert_eq!((chain.premises.len(), chain.certainty), (2, Certainty::Certain));
    assert_eq!(
        names(&store, chain.nodes().unwrap().into_iter().map(str::to_string)),
        ["test_create_order", "create_order", "insert_order"]
    );
}

#[test]
fn an_endpoint_reaches_the_table_its_handler_writes_through_a_call() {
    let (_dir, store) = indexed();
    let found = derive(&store, Rule::Reaches, "POST /orders", Given::From);
    let to_table: Vec<&Derived> = found.facts.iter().filter(|f| f.to == table_id("orders")).collect();
    assert_eq!(to_table.len(), 1);
    let types: Vec<EdgeType> = to_table[0].premises.iter().map(|p| p.edge_type).collect();
    assert_eq!(types, [EdgeType::ExposesApi, EdgeType::Calls, EdgeType::WritesTo]);
    assert_eq!(to_table[0].certainty, Certainty::Certain);

    // The same fact found from the table.
    let back = derive(&store, Rule::Reaches, "orders", Given::To);
    assert!(back.facts.contains(to_table[0]), "{:?}", back.facts);
}

#[test]
fn an_endpoint_reaches_the_table_behind_another_endpoint_as_a_guess() {
    let (_dir, store) = indexed();
    let found = derive(&store, Rule::Reaches, "POST /api/orders", Given::From);
    let fact = found
        .facts
        .iter()
        .find(|f| f.to == table_id("orders"))
        .expect("it gets there");
    assert_eq!(fact.certainty, Certainty::Maybe, "the request was matched by its URL");
    let types: Vec<EdgeType> = fact.premises.iter().map(|p| p.edge_type).collect();
    assert!(types.contains(&EdgeType::CallsApi), "{types:?}");
    let back = derive(&store, Rule::Reaches, "orders", Given::To);
    assert!(back.facts.contains(fact), "{:?}", back.facts);
}

/// Two services that write and read a table of one name, and nothing else.
#[test]
fn two_pieces_of_code_that_meet_at_a_table_name_are_a_guess_from_either_end() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, sql) in [
        ("a/write.py", "INSERT INTO orders VALUES (1)"),
        ("a/read.py", "SELECT id FROM orders"),
        ("b/write.py", "INSERT INTO orders VALUES (1)"),
        ("b/read.py", "SELECT id FROM orders"),
    ] {
        let name = path.replace(['/', '.'], "_");
        std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        std::fs::write(
            root.join(path),
            format!("import sqlite3\n\n\ndef {name}(cur):\n    cur.execute(\"{sql}\")\n"),
        )
        .unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    for (start, given, sure, guess) in [
        ("a_write_py", Given::From, "a_read_py", "b_read_py"),
        ("b_write_py", Given::From, "b_read_py", "a_read_py"),
        ("a_read_py", Given::To, "a_write_py", "b_write_py"),
        ("b_read_py", Given::To, "b_write_py", "a_write_py"),
    ] {
        let found = derive(&store, Rule::Affects, start, given);
        let fact = |name: &str| {
            let far = id(&store, name);
            let end = |f: &&Derived| {
                if given == Given::From {
                    f.to == far
                } else {
                    f.from == far
                }
            };
            found.facts.iter().find(end).expect("reached").clone()
        };
        let (sure, guess) = (fact(sure), fact(guess));
        assert_eq!((sure.certainty, sure.by_name.len()), (Certainty::Certain, 0), "{start}");
        assert_eq!(
            (guess.certainty, guess.by_name.as_slice()),
            (Certainty::Maybe, &[1][..]),
            "{start}"
        );
        // Each premise is certain by itself; that they follow from each other is not.
        assert!(guess.premises.iter().all(|p| p.method == method::STATIC));
        let sold = Derived {
            by_name: Vec::new(),
            certainty: Certainty::Certain,
            ..guess
        };
        let said = check(&sold, &store).unwrap().unwrap_err();
        assert!(said.contains("meet at the name of a table only"), "{said}");
        // One fact for the table, however many sides lead to it.
        let tables = found
            .facts
            .iter()
            .filter(|f| f.to == table_id("orders") || f.from == table_id("orders"));
        assert_eq!(tables.count(), 1);
    }
    // The walk behind the impact tool holds it the same way.
    let found = impact(&store, &[id(&store, "a_write_py")], &WalkOptions::default()).unwrap();
    let how = |name: &str| {
        let is_it = |r: &&Reached| r.node.name == name;
        found.affected.iter().find(is_it).expect("reached").method.as_str()
    };
    assert_eq!((how("a_read_py"), how("b_read_py")), (method::STATIC, method::INFERRED));
}

#[test]
fn a_request_flows_through_the_endpoint_and_the_queue_to_the_email() {
    let (_dir, store) = indexed();
    let found = derive(
        &store,
        Rule::FlowsTo,
        "web_gateway.src.ordersClient.createOrder",
        Given::From,
    );
    let email = id(&store, "sendEmail");
    let fact = found.facts.iter().find(|f| f.to == email).expect("it gets there");
    assert_eq!(fact.premises.len(), 6);
    assert_eq!(fact.certainty, Certainty::Maybe, "its first premise is a URL match");
    // Edges without a target are handed out, never walked.
    assert!(found.unresolved.iter().any(|e| e.to == "unresolved:render"));
    assert!(found.facts.iter().all(|f| !f.to.starts_with("unresolved:")));
    assert_eq!(found.stopped, None);
}

#[test]
fn services_depend_on_each_other_directly_or_through_others() {
    let (_dir, store) = indexed();
    let service = |name: &str| argus_core::service_id(name);
    let on_orders = explore(
        &store,
        Rule::DependsOn,
        &[service("orders_api")],
        Given::To,
        &Bounds::of(Rule::DependsOn, None),
    )
    .unwrap();
    let mut who: Vec<(String, Certainty)> = on_orders
        .facts
        .iter()
        .map(|f| {
            (
                store.nodes(std::slice::from_ref(&f.from)).unwrap()[0].name.clone(),
                f.certainty,
            )
        })
        .collect();
    who.sort();
    assert_eq!(
        who,
        [
            ("notifier".to_string(), Certainty::Certain),
            ("web_gateway".to_string(), Certainty::Maybe)
        ]
    );
}

#[test]
fn the_same_question_derives_the_same_bytes_and_bounds_say_so() {
    let (_dir, store) = indexed();
    let once = derive(&store, Rule::Affects, "orders", Given::From);
    let again = derive(&store, Rule::Affects, "orders", Given::From);
    assert_eq!(
        serde_json::to_string(&once.facts).unwrap(),
        serde_json::to_string(&again.facts).unwrap()
    );
    let start = [id(&store, "orders")];
    let cut = |bounds: Bounds| explore(&store, Rule::Affects, &start, Given::From, &bounds).unwrap();
    let all = Bounds::of(Rule::Affects, None);
    let one_step = cut(Bounds { steps: 1, ..all });
    assert_eq!(one_step.stopped, Some(Stopped::Steps));
    assert!(one_step.facts.iter().all(|f| f.premises.len() == 1));
    let few = cut(Bounds { nodes: 3, ..all });
    assert_eq!((few.stopped, few.facts.len()), (Some(Stopped::Nodes), 2));
    let late = cut(Bounds {
        until: Some(std::time::Instant::now()),
        ..all
    });
    assert_eq!((late.stopped, late.facts.len()), (Some(Stopped::Time), 0));
}

#[test]
fn a_false_proof_is_refused() {
    let (_dir, store) = indexed();
    let found = derive(&store, Rule::Covers, "insert_order", Given::To);
    let good = found.facts.iter().find(|f| f.premises.len() == 2).unwrap().clone();
    assert_eq!(check(&good, &store).unwrap(), Ok(()));
    let refused = |f: Derived, why: &str| {
        let said = check(&f, &store).unwrap().unwrap_err();
        assert!(said.contains(why), "{said}");
    };
    // A premise left out: the chain does not connect.
    let mut gap = good.clone();
    gap.premises.remove(0);
    refused(gap, "do not lead from one end to the other");
    // Ends that the premises do not have.
    refused(
        Derived {
            to: id(&store, "find_order"),
            ..good.clone()
        },
        "do not lead from one end to the other",
    );
    // An edge the graph does not have: another line, another target.
    let mut moved = good.clone();
    moved.premises[1].start_line += 1;
    refused(moved, "the graph has no such edge any more");
    // A guess sold as certain.
    let mut sure = good.clone();
    sure.certainty = Certainty::Maybe;
    refused(sure, "surer than its weakest premise");
    // An edge type the rule does not follow.
    refused(
        Derived {
            rule: Rule::DependsOn,
            ..good.clone()
        },
        "do not lead from one end to the other",
    );
    refused(
        Derived {
            premises: Vec::new(),
            ..good.clone()
        },
        "no premise",
    );
    // An edge without a known target is never a premise.
    let call = store
        .edges(
            &[id(&store, "handleOrderCreated")],
            &[EdgeType::Calls],
            argus_core::Direction::Out,
        )
        .unwrap()
        .into_iter()
        .find(|e| e.method == method::UNRESOLVED)
        .unwrap();
    refused(
        Derived {
            rule: Rule::Covers,
            from: call.from.clone(),
            to: call.to.clone(),
            premises: vec![call],
            by_name: Vec::new(),
            certainty: Certainty::Unknown,
        },
        "surer than its weakest premise",
    );
    assert_eq!(store.nodes(&[good.to]).unwrap()[0].label, NodeLabel::Symbol);
}
