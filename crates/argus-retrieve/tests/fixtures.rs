//! Retrieval on the mixed Python and TypeScript fixture: three services joined
//! by an HTTP call and a queue.
use argus_core::{method, EdgeType, NodeLabel};
use argus_retrieve::*;
use argus_store::{GraphStore, Store};
use std::path::Path;

fn indexed() -> (tempfile::TempDir, Store) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot");
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    let report = index_repo(&store, &root, &IndexOptions::default()).unwrap();
    assert_eq!(
        (report.indexed, report.failed.len()),
        (17, 0),
        "15 source files and 2 package.json outlines"
    );
    (dir, store)
}

fn id(store: &Store, qualified_name: &str) -> String {
    store
        .find(qualified_name)
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("missing {qualified_name}"))
        .id
}

fn names(list: &[Reached]) -> Vec<&str> {
    list.iter().map(|r| r.node.qualified_name.as_str()).collect()
}

#[test]
fn a_named_symbol_is_the_seed_and_the_pack_follows_it_across_services() {
    let (_dir, store) = indexed();
    let pack = evidence_pack(
        &store,
        "create_order must validate the payload",
        &PackOptions::default(),
    )
    .unwrap();
    assert_eq!(
        pack.seeds[0].qualified_name, "orders_api.routes.create_order",
        "{:?}",
        pack.seeds
    );
    let text = &pack.text;
    let last = text.trim_end().lines().last().unwrap();
    let expected = format!(
        "# Context for: create_order must validate the payload

## In short
- Changing `create_order` affects at least 1 symbol(s) in 1 file, in 2 steps; matched by path only.
- Covered by at least 1 test(s) in 1 file.
Edges without a mark were resolved from the source and need no re-checking; only those marked inferred or unresolved do.

## Start here
orders_api/routes.py:10-15  function create_order
```
@router.post(\"\")
def create_order(payload: dict):
    \"\"\"Create an order and announce it.\"\"\"
    order_id = insert_order(payload[\"customer_id\"], payload[\"total\"])
    publish_order_created(order_id)
    return {{\"id\": order_id}}
```

## Used by (affected if the starting points change)
hop 2 web_gateway/src/ordersClient.ts [inferred 0.60]: createOrder 12-15

## Tests to run
orders_api/tests/test_routes.py: test_create_order 5-7

## Uses (what the starting points call or depend on)
orders_api/events.py:7-17  def publish_order_created(order_id)  -- Tell the other services that an order exists.
orders_api/repo.py:13-20  def insert_order(customer_id, total)  -- Store a new order and return its id.

## APIs, tables and queues
affects endpoint POST /orders
{last}
"
    );
    assert_eq!(*text, expected);
    assert!(
        pack.services.contains(&"orders_api".to_string()) && pack.services.contains(&"web_gateway".to_string()),
        "{:?}",
        pack.services
    );
    assert!(pack.files.contains(&"orders_api/routes.py".to_string()));
    assert!(pack.tokens <= pack.budget && pack.tokens == budget::count(text));
    assert!(text.trim_end().lines().last().unwrap().starts_with("commit "), "{text}");
    assert_eq!(pack.omitted, 0);

    // Same graph, same task: byte-identical text.
    let again = evidence_pack(
        &store,
        "create_order must validate the payload",
        &PackOptions::default(),
    )
    .unwrap();
    assert_eq!(again.text, pack.text);
}

#[test]
fn the_way_between_two_names_crosses_the_services_and_marks_what_is_a_guess() {
    let (_dir, store) = indexed();
    let pack = |task: &str| evidence_pack(&store, task, &PackOptions::default()).unwrap().text;
    let text = pack("how does createOrder reach insert_order");
    let way = "do.

## From createOrder to insert_order
sends a request to endpoint POST /orders at web_gateway/src/ordersClient.ts:13 [inferred 0.60]
is handled by create_order at orders_api/routes.py:10
calls insert_order at orders_api/routes.py:13

## Start here
";
    assert!(text.contains(way), "{text}");
    let text = pack("sendEmail is late after create_order");
    let way = "
## From create_order to sendEmail
calls publish_order_created at orders_api/routes.py:14
publishes to queue order.created at orders_api/events.py:12
is consumed by handleOrderCreated at notifier/src/consumer.ts:28
calls sendEmail at notifier/src/consumer.ts:21

## Start here
";
    assert!(text.contains(way), "{text}");
}

#[test]
fn a_small_budget_keeps_the_seed_and_says_what_was_left_out() {
    let (_dir, store) = indexed();
    let opts = PackOptions {
        budget: 260,
        ..PackOptions::default()
    };
    let pack = evidence_pack(&store, "handleOrderCreated should retry the email", &opts).unwrap();
    assert!(pack.tokens <= 260, "{} tokens\n{}", pack.tokens, pack.text);
    assert!(
        pack.text.contains("async function handleOrderCreated(message"),
        "{}",
        pack.text
    );
    assert!(
        pack.omitted > 0 && pack.text.contains("more symbol(s) not shown"),
        "{}",
        pack.text
    );
    assert!(pack.text.trim_end().lines().last().unwrap().starts_with("commit "));

    let none = evidence_pack(&store, "zzzqqq kubernetes autoscaling", &PackOptions::default()).unwrap();
    assert!(
        none.seeds.is_empty() && none.text.contains("No symbol in the code graph matches"),
        "{}",
        none.text
    );
}

#[test]
fn a_measured_section_stands_before_the_code_and_costs_the_rest_its_room() {
    let (_dir, store) = indexed();
    let task = "create_order must validate the payload";
    let pack = |budget: usize, measured: Option<String>| {
        let opts = PackOptions {
            budget,
            measured,
            ..PackOptions::default()
        };
        evidence_pack(&store, task, &opts).unwrap()
    };
    let plain = pack(1500, None);
    let section = "## Measured: where the time goes\n1. orders_api/repo.py:13-17 insert_order: 60%";
    let with = pack(1500, Some(section.to_string()));
    let (before, after) = with
        .text
        .split_once(&format!("\n{section}\n\n## Start here\n"))
        .unwrap();
    // With room for everything the rest is the pack as it was.
    assert_eq!(format!("{before}\n## Start here\n{after}"), plain.text);
    assert!(with.tokens <= 1500 && with.tokens > plain.tokens);

    // Its tokens are taken from the rest, never added to the budget.
    let long = format!(
        "{section}\n{}",
        "2. orders_api/repo.py:20-27 find_order: 9%\n".repeat(20)
    );
    let (plain, with) = (pack(700, None), pack(700, Some(long.clone())));
    assert!(with.text.contains(long.trim_end()), "{}", with.text);
    assert!(
        with.tokens <= 700 && plain.tokens <= 700,
        "{} {}",
        with.tokens,
        plain.tokens
    );
    assert!(with.text.len() - long.len() < plain.text.len());

    // The source of a starting point stands there once.
    let source = "def create_order(payload: dict):\n    \"\"\"Create an order and announce it.\"\"\"";
    assert_eq!(plain.text.matches(source).count(), 1);
    let lines = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/polyglot/orders_api/routes.py"),
    )
    .unwrap();
    let lines: Vec<&str> = lines.lines().skip(9).take(6).collect();
    let section = format!("{section}\nSource of 1:\n```\n{}\n```", lines.join("\n"));
    let with = pack(1500, Some(section));
    assert_eq!(with.text.matches(source).count(), 1, "{}", with.text);
    let start = "\n## Start here\norders_api/routes.py:10-15  function create_order  (in the source above)\n";
    assert!(with.text.contains(start), "{}", with.text);
}

#[test]
fn unverified_edges_are_listed_for_the_reader_to_check() {
    let (_dir, store) = indexed();
    let pack = evidence_pack(
        &store,
        "handleOrderCreated should retry the email",
        &PackOptions::default(),
    )
    .unwrap();
    let text = &pack.text;
    assert!(text.contains("## Check before relying on these"), "{text}");
    assert!(
        text.contains("uses table customers [inferred 0.50] at notifier/src/consumer.ts:18\n"),
        "{text}"
    );
    assert!(
        text.contains(
            "handleOrderCreated -> render  CALLS unresolved (several candidates)  at notifier/src/consumer.ts:20\n"
        ),
        "{text}"
    );
    assert!(text.contains("uses queue order.created\n"), "{text}");
    assert_eq!((pack.unresolved_edges, pack.inferred_edges >= 1), (1, true));
}

#[test]
fn impact_crosses_a_service_boundary_through_an_endpoint() {
    let (_dir, store) = indexed();
    let found = impact(
        &store,
        &[id(&store, "orders_api.routes.create_order")],
        &WalkOptions::default(),
    )
    .unwrap();
    assert_eq!(
        names(&found.affected),
        [
            "web_gateway.src.ordersClient.createOrder",
            "web_gateway.src.routes.createOrderHandler"
        ]
    );
    assert!(
        found
            .affected
            .iter()
            .all(|r| r.method == method::INFERRED && r.confidence <= 0.60),
        "a URL match is never verified"
    );
    assert_eq!(found.inferred_paths, 2);
    assert_eq!(names(&found.tests), ["orders_api.tests.test_routes.test_create_order"]);
    assert_eq!(
        found.endpoints.iter().map(|r| r.node.name.as_str()).collect::<Vec<_>>(),
        ["POST /orders"]
    );
    assert_eq!(found.services, ["orders_api", "web_gateway"]);
    assert_eq!(
        found.files,
        [
            "orders_api/routes.py",
            "web_gateway/src/ordersClient.ts",
            "web_gateway/src/routes.ts"
        ]
    );

    // A leaf with one caller: the test that reaches it is found, nothing else.
    let leaf = impact(
        &store,
        &[id(&store, "notifier.src.audit.AuditLog.recordDelivery")],
        &WalkOptions::default(),
    )
    .unwrap();
    assert!(
        names(&leaf.affected).contains(&"notifier.src.consumer.handleOrderCreated"),
        "{:?}",
        names(&leaf.affected)
    );
    assert_eq!(leaf.services, ["notifier"]);
    // Depth bounds the walk.
    let near = impact(
        &store,
        &[id(&store, "orders_api.routes.create_order")],
        &WalkOptions {
            depth: 1,
            ..WalkOptions::default()
        },
    )
    .unwrap();
    assert!(near.affected.is_empty() && near.endpoints.len() == 1);
}

#[test]
fn a_trace_follows_the_request_through_the_queue_to_the_email() {
    let (_dir, store) = indexed();
    let opts = WalkOptions {
        depth: 6,
        ..WalkOptions::default()
    };
    let down = trace(
        &store,
        &id(&store, "web_gateway.src.ordersClient.createOrder"),
        true,
        &opts,
    )
    .unwrap()
    .unwrap();
    let path: Vec<(u8, &str)> = down.steps.iter().map(|r| (r.hops, r.node.name.as_str())).collect();
    for step in [
        (1, "POST /orders"),
        (2, "create_order"),
        (3, "publish_order_created"),
        (4, "order.created"),
        (5, "handleOrderCreated"),
        (6, "sendEmail"),
    ] {
        assert!(path.contains(&step), "{step:?} missing in {path:?}");
    }
    // The call site of each step is on its edge.
    let publish = down
        .steps
        .iter()
        .find(|r| r.node.name == "publish_order_created")
        .unwrap();
    assert_eq!(
        (publish.via.evidence_file.as_str(), publish.via.start_line),
        ("orders_api/routes.py", 14)
    );

    let up = trace(&store, &id(&store, "notifier.src.mailer.sendEmail"), false, &opts)
        .unwrap()
        .unwrap();
    assert!(
        names(&up.steps).contains(&"web_gateway.src.ordersClient.createOrder"),
        "{:?}",
        names(&up.steps)
    );
    assert!(trace(&store, "no-such-id", true, &opts).unwrap().is_none());
}

#[test]
fn dependencies_list_both_directions_with_provenance() {
    let (_dir, store) = indexed();
    let deps = dependencies(&store, &id(&store, "notifier.src.consumer.handleOrderCreated"))
        .unwrap()
        .unwrap();
    let uses: Vec<(EdgeType, &str, &str)> = deps
        .uses
        .iter()
        .map(|(e, n)| (e.edge_type, n.name.as_str(), e.method.as_str()))
        .collect();
    for want in [
        (EdgeType::Calls, "sendEmail", "static"),
        // `audit = auditLog`, which is written to be a `new AuditLog()`.
        (EdgeType::Calls, "recordDelivery", "static"),
        (EdgeType::Calls, "render", "unresolved"),
        // The table is in the database of another service.
        (EdgeType::ReadsFrom, "customers", "inferred"),
        (EdgeType::Consumes, "order.created", "static"),
    ] {
        assert!(uses.contains(&want), "{want:?} missing in {uses:?}");
    }
    assert!(deps
        .used_by
        .iter()
        .any(|(e, n)| e.edge_type == EdgeType::TestedBy && n.is_test));
    assert!(dependencies(&store, "no-such-id").unwrap().is_none());
}

#[test]
fn text_resolves_to_symbols_files_services_and_resources() {
    let (_dir, store) = indexed();
    let labels = |t: &str| {
        resolve_targets(&store, t)
            .unwrap()
            .into_iter()
            .map(|n| (n.label, n.name))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels("orders_api/routes.py"),
        [
            (NodeLabel::Symbol, "create_order".to_string()),
            (NodeLabel::Symbol, "get_order".to_string())
        ]
    );
    assert_eq!(
        labels("POST /orders"),
        [(NodeLabel::ApiEndpoint, "POST /orders".to_string())]
    );
    assert_eq!(labels("customers"), [(NodeLabel::DbTable, "customers".to_string())]);
    assert_eq!(
        labels("order.created"),
        [(NodeLabel::Queue, "order.created".to_string())]
    );
    assert_eq!(labels("notifier"), [(NodeLabel::Service, "notifier".to_string())]);
    assert_eq!(
        labels("handleOrderCreated")[0],
        (NodeLabel::Symbol, "handleOrderCreated".to_string())
    );
    assert!(labels("no such thing").is_empty() && labels("  ").is_empty());
}

#[test]
fn the_architecture_summary_names_what_connects_the_services() {
    let (_dir, store) = indexed();
    let text = architecture(&store, None).unwrap();
    for line in [
        "- web_gateway: depends on orders_api [inferred 0.60]; used by nothing",
        "- notifier: depends on orders_api; used by nothing",
        "- POST /orders  handled by orders_api.routes.create_order  called by web_gateway.src.ordersClient.createOrder [inferred 0.60]",
        "- order.created  published by orders_api.events.publish_order_created  consumed by notifier.src.consumer.handleOrderCreated",
        "- orders  written by orders_api.repo.insert_order  read by orders_api.repo.find_order",
    ] {
        assert!(text.contains(line), "{line}\n---\n{text}");
    }
    let only = architecture(&store, Some("notifier")).unwrap();
    assert!(
        only.contains("order.created") && !only.contains("POST /api/orders"),
        "{only}"
    );
}

#[test]
fn the_overview_counts_the_guesses_by_the_kind_of_edge() {
    let (_dir, store) = indexed();
    let text = overview(&store, &[]).unwrap();
    let unsure = text.split("\n## Where the graph is unsure\n").nth(1).unwrap();
    assert_eq!(
        unsure.split("commit ").next().unwrap(),
        "Inferred: 2 EXPOSES_API, 2 CALLS_API, 2 READS_FROM, 1 DEPENDS_ON.\n\
         Unresolved: 1 CALLS.\n\
         Inferred edges are guesses: by a name, by the path of a request or through a base type. Unresolved edges \
         have several candidates and no target.\n"
    );
}

/// Who writes a table is no thing that the table uses, and a table that a function writes is
/// no user of the function.
#[test]
fn a_table_and_a_queue_are_told_with_who_reads_and_who_writes_them() {
    let (_dir, store) = indexed();
    let text_of = |target: &str| {
        let found = resolve_targets(&store, target).unwrap();
        let deps = dependencies(&store, &found[0].id).unwrap().unwrap();
        render_deps(&deps, "c0ffee1", 2000)
    };
    for (target, wanted) in [
        (
            "table orders",
            "## Read by (1)\n\
             READS_FROM orders_api/repo.py: find_order 23-27 at 26\n\
             ## Written by (1)\n\
             WRITES_TO orders_api/repo.py: insert_order 13-20 at 17\n\
             commit c0ffee1\n",
        ),
        (
            "order.created",
            "## Taken by (1)\n\
             CONSUMES notifier/src/consumer.ts: handleOrderCreated 16-23 at 28\n\
             ## Sent by (1)\n\
             PUBLISHES orders_api/events.py: publish_order_created 7-17 at 12\n\
             commit c0ffee1\n",
        ),
        (
            "insert_order",
            "## Used by (1)\n\
             CALLS orders_api/routes.py: create_order 10-15 at 13\n\
             ## Uses (2), at lines of orders_api/repo.py\n\
             CALLS orders_api/repo.py: connect 9-10 at 15\n\
             WRITES_TO: table orders at 17\n\
             commit c0ffee1\n",
        ),
        (
            "publish_order_created",
            "## Used by (1)\n\
             CALLS orders_api/routes.py: create_order 10-15 at 14\n\
             ## Uses (1), at lines of orders_api/events.py\n\
             PUBLISHES: queue order.created at 12\n\
             commit c0ffee1\n",
        ),
    ] {
        let text = text_of(target);
        let (_, lists) = text.split_once('\n').unwrap();
        assert_eq!(lists, wanted, "{target}");
    }
}

#[test]
fn changing_a_table_affects_the_code_that_writes_it_too() {
    let (_dir, store) = indexed();
    let orders = resolve_targets(&store, "orders").unwrap();
    assert_eq!(orders[0].label, NodeLabel::DbTable);
    let found = impact(&store, &[orders[0].id.clone()], &WalkOptions::default()).unwrap();
    let direct: Vec<&str> = found
        .affected
        .iter()
        .filter(|r| r.hops == 1)
        .map(|r| r.node.name.as_str())
        .collect();
    assert_eq!(direct, ["find_order", "insert_order"], "the reader and the writer");
    assert!(names(&found.affected).contains(&"orders_api.routes.create_order"));
    assert_eq!(names(&found.tests), ["orders_api.tests.test_routes.test_create_order"]);
    // Of a queue: who takes from it and who sends to it.
    let queue = resolve_targets(&store, "order.created").unwrap();
    let found = impact(&store, &[queue[0].id.clone()], &WalkOptions::default()).unwrap();
    assert!(names(&found.affected).contains(&"orders_api.events.publish_order_created"));
    assert!(names(&found.affected).contains(&"notifier.src.consumer.handleOrderCreated"));
    // A writer is affected by its table, not by what else writes the table's
    // neighbours: from a symbol the walk is as it was.
    let leaf = impact(
        &store,
        &[id(&store, "orders_api.repo.find_order")],
        &WalkOptions::default(),
    )
    .unwrap();
    assert!(!names(&leaf.affected).contains(&"orders_api.repo.insert_order"));
}

#[test]
fn impact_counts_the_calls_that_only_share_the_name() {
    let (_dir, store) = indexed();
    // `tpl.render(...)` in the consumer may be this `render` or the one of the
    // web gateway: the graph does not know, and the impact says so.
    let found = impact(
        &store,
        &[id(&store, "notifier.src.templates.render")],
        &WalkOptions::default(),
    )
    .unwrap();
    assert!(found.affected.is_empty());
    assert_eq!(found.same_name, 1);
    let place = &found.same_name_places[0];
    assert_eq!(
        (place.name.as_str(), place.path.as_str(), place.line),
        ("render", "notifier/src/consumer.ts", 20)
    );
    let text = render_impact(&found, "c0ffee1", 2000);
    assert!(
        text.contains("1 more call(s) name `render` and their target is not known: notifier/src/consumer.ts:20"),
        "{text}"
    );
    // A call the source resolves is not counted again.
    let sent = impact(
        &store,
        &[id(&store, "notifier.src.mailer.sendEmail")],
        &WalkOptions::default(),
    )
    .unwrap();
    assert_eq!((sent.same_name, sent.same_name_places.len()), (0, 0));
    assert!(!render_impact(&sent, "", 2000).contains("more call(s) name"));
}

#[test]
fn a_name_of_a_module_and_of_a_service_gives_both() {
    let (_dir, store) = indexed();
    let found: Vec<(NodeLabel, String)> = resolve_targets(&store, "orders_api")
        .unwrap()
        .into_iter()
        .map(|n| (n.label, n.name))
        .collect();
    assert_eq!(
        found,
        [
            (NodeLabel::Service, "orders_api".to_string()),
            (NodeLabel::Symbol, "orders_api".to_string())
        ],
        "the service comes first: it has edges, the empty package has none"
    );
    // Everything that depends on the service is affected by it.
    let ids: Vec<String> = resolve_targets(&store, "orders_api")
        .unwrap()
        .into_iter()
        .map(|n| n.id)
        .collect();
    let found = impact(&store, &ids, &WalkOptions::default()).unwrap();
    assert_eq!(
        found
            .dependent_services
            .iter()
            .map(|r| r.node.name.as_str())
            .collect::<Vec<_>>(),
        ["notifier", "web_gateway"]
    );
    // The way the answers print a resource can be asked again.
    for (asked, label) in [
        ("table orders", NodeLabel::DbTable),
        ("queue order.created", NodeLabel::Queue),
        ("endpoint POST /orders", NodeLabel::ApiEndpoint),
        ("service notifier", NodeLabel::Service),
    ] {
        let found = resolve_targets(&store, asked).unwrap();
        assert_eq!(found.iter().map(|n| n.label).collect::<Vec<_>>(), [label], "{asked}");
    }
}

#[test]
fn a_flow_ends_at_a_table_and_a_table_can_be_asked_for() {
    let (_dir, store) = indexed();
    let opts = WalkOptions {
        depth: 6,
        ..WalkOptions::default()
    };
    let down = trace(&store, &id(&store, "orders_api.routes.create_order"), true, &opts)
        .unwrap()
        .unwrap();
    let steps: Vec<(u8, &str)> = down.steps.iter().map(|r| (r.hops, r.node.name.as_str())).collect();
    assert!(steps.contains(&(2, "orders")), "{steps:?}");
    assert!(
        !steps.iter().any(|s| s.1 == "find_order"),
        "a table runs nothing: {steps:?}"
    );
    let table = resolve_targets(&store, "orders").unwrap();
    let up = trace(&store, &table[0].id, false, &opts).unwrap().unwrap();
    assert!(names(&up.steps).contains(&"orders_api.repo.insert_order"));
    assert!(names(&up.steps).contains(&"web_gateway.src.routes.createOrderHandler"));
}

#[test]
fn every_far_result_has_the_chain_that_reached_it() {
    let (_dir, store) = indexed();
    let start = id(&store, "orders_api.repo.insert_order");
    let found = dependents_of(&store, std::slice::from_ref(&start), &WalkOptions::default()).unwrap();
    let far = found.reached.iter().find(|r| r.node.name == "createOrder").unwrap();
    assert_eq!(far.hops, 3);
    let chain = found.chain(&far.node.id);
    let types: Vec<EdgeType> = chain.iter().map(|e| e.edge_type).collect();
    assert_eq!(types, [EdgeType::Calls, EdgeType::ExposesApi, EdgeType::CallsApi]);
    assert_eq!(chain[0].to, start, "from the start to the far result");
    for r in &found.reached {
        assert_eq!(found.chain(&r.node.id).len(), usize::from(r.hops), "{}", r.node.name);
        assert_eq!(found.chain(&r.node.id).last(), Some(&r.via));
    }
    assert!(found.chain(&start).is_empty() && found.chain("no-such-id").is_empty());
}

#[test]
fn an_answer_writes_a_path_once_and_marks_every_line() {
    let (_dir, store) = indexed();
    let found = impact(
        &store,
        &[id(&store, "orders_api.repo.insert_order")],
        &WalkOptions::default(),
    )
    .unwrap();
    let text = render_impact(&found, "c0ffee1", 2000);
    assert_eq!(
        text,
        "# Impact of changing orders_api/repo.py: insert_order\n\
         at least 4 symbol(s) affected in 3 file(s), 2 service(s); at least 1 test(s).\n\
         More lies behind the last step.\n\
         Not verified: 0 unresolved edge(s) near the targets, 1 affected symbol(s) reached only by a guess.\n\
         ## Affected code (4)\n\
         hop 1 orders_api/routes.py: create_order 10-15 at 13\n\
         hop 2 orders_api/repo.py: find_order 23-27\n\
         hop 3 orders_api/routes.py: get_order 18-24\n\
         hop 3 web_gateway/src/ordersClient.ts [inferred 0.60]: createOrder 12-15\n\
         ## Tests to run (1)\n\
         hop 2 orders_api/tests/test_routes.py: test_create_order 5-7\n\
         ## APIs, tables and queues (2)\n\
         hop 2: endpoint POST /orders\n\
         hop 1: table orders\n\
         services: orders_api, web_gateway\n\
         commit c0ffee1\n"
    );
    // The chain of a far result, when it is asked for.
    assert_eq!(
        render_impact_chain(&found, "createOrder", 2000).unwrap(),
        "## How createOrder is reached (3 steps)\n\
         create_order calls insert_order at orders_api/routes.py:13\n\
         create_order handles endpoint POST /orders at orders_api/routes.py:10\n\
         createOrder sends a request to endpoint POST /orders at web_gateway/src/ordersClient.ts:13 [inferred 0.60]\n"
    );
    assert!(render_impact_chain(&found, "no_such_name", 2000).is_none());
    let deps = dependencies(&store, &id(&store, "notifier.src.consumer.handleOrderCreated"))
        .unwrap()
        .unwrap();
    assert_eq!(
        render_deps(&deps, "c0ffee1", 2000),
        "# Dependencies of notifier/src/consumer.ts:16-23  function handleOrderCreated  async function handleOrderCreated(message, audit = auditLog, tpl = templates)  -- Email the customer of a new order.\n\
         ## Used by (2)\n\
         REFERENCES notifier/src/consumer.ts: start 26-29 at 28\n\
         TESTED_BY notifier/src/consumer.test.ts: handleOrderCreated.records_the_delivery_of_the_email 6-14 at 11\n\
         ## Uses (5), at lines of notifier/src/consumer.ts\n\
         CALLS notifier/src/audit.ts: AuditLog.recordDelivery 14-16 at 22\n\
         CALLS notifier/src/mailer.ts: sendEmail 26-28 at 21\n\
         CONSUMES: queue order.created at 28\n\
         READS_FROM [inferred 0.50]: table customers at 18\n\
         CALLS [unresolved 0.00]: render at 20\n\
         commit c0ffee1\n"
    );
    let flow = trace(
        &store,
        &id(&store, "orders_api.routes.create_order"),
        true,
        &WalkOptions::default(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        render_trace(&flow, "c0ffee1", 2000),
        "# Flow: what runs after orders_api/routes.py:10-15  function create_order\n\
         hop 1 orders_api/events.py from orders_api/routes.py: publish_order_created 7-17 at 14\n\
         hop 1 orders_api/repo.py from orders_api/routes.py: insert_order 13-20 at 13\n\
         hop 2 from orders_api/events.py: queue order.created at 12\n\
         hop 2 from orders_api/repo.py: table orders at 17\n\
         hop 2 orders_api/repo.py: connect 9-10 at 15\n\
         hop 3 notifier/src/consumer.ts: handleOrderCreated 16-23 at 28\n\
         commit c0ffee1\n"
    );
    assert_eq!(
        render_trace_chain(&flow, "order.created", 2000).unwrap(),
        "## How queue order.created is reached (2 steps)\n\
         create_order calls publish_order_created at orders_api/routes.py:14\n\
         publish_order_created publishes to queue order.created at orders_api/events.py:12\n"
    );
    // A small budget drops lines, says how many entries went with them, and
    // never cuts one.
    let small = render_impact(&found, "c0ffee1", 120);
    assert!(
        small.contains("line(s) not shown") && small.ends_with("commit c0ffee1\n"),
        "{small}"
    );
}
