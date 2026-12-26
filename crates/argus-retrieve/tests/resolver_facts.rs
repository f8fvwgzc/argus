//! What the readers write down about types is for the resolver alone: no text that
//! can reach a model may change by it, other than by the links it leads to.
use argus_core::{fact, method, Direction, EdgeType, ParsedFile, SymbolRec};
use argus_retrieve::*;
use argus_store::{GraphStore, Store};
use std::path::Path;

const FILES: [(&str, &str); 4] = [
    (
        "src/main/java/shop/OrderController.java",
        "package shop;\n\npublic class OrderController {\n    private final OrderMapper mapper;\n\n    \
         /** Shows one order. */\n    public OrderView show(OrderStore store, long id) {\n        \
         return this.mapper.convert(store.load(id));\n    }\n}\n",
    ),
    (
        "src/main/java/shop/OrderMapper.java",
        "package shop;\n\npublic class OrderMapper {\n    public OrderView convert(Order order) {\n        \
         return new OrderView(order);\n    }\n}\n",
    ),
    (
        "src/main/java/shop/ItemMapper.java",
        "package shop;\n\npublic class ItemMapper {\n    public ItemView convert(Item item) {\n        \
         return new ItemView(item);\n    }\n}\n",
    ),
    (
        "src/main/java/shop/OrderStore.java",
        "package shop;\n\npublic class OrderStore {\n    public Order load(long id) {\n        \
         return new Order(id);\n    }\n}\n",
    ),
];

fn is_for_the_resolver(kind: &str) -> bool {
    [fact::TYPED, fact::FIELD, fact::RETURNS].contains(&kind)
}

/// The same graph with and without the facts about types.
fn graphs(root: &Path, dir: &Path) -> (Store, Store) {
    for (path, text) in FILES {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let with = Store::open(&dir.join("with.lbug")).unwrap();
    index_repo(&with, root, &IndexOptions::default()).unwrap();

    let without = Store::open(&dir.join("without.lbug")).unwrap();
    let (name, commit) = with.repository().unwrap().unwrap();
    without.set_repository(&name, &commit).unwrap();
    let scanned = argus_index::scan(root, IndexOptions::default().service_depth).unwrap();
    let parsed = argus_index::parse_many(&scanned).into_iter();
    let stripped: Vec<ParsedFile> = parsed
        .map(|(_, file)| {
            let mut file = file.unwrap();
            file.facts.retain(|f| !is_for_the_resolver(&f.kind));
            file
        })
        .collect();
    without.insert_parsed_bulk(&stripped, &commit, 0).unwrap();
    let input = with.load_resolve_input().unwrap();
    for kind in [fact::TYPED, fact::FIELD, fact::RETURNS] {
        assert!(input.facts.iter().any(|f| f.kind == kind), "no {kind} to look for");
    }
    let resolved = argus_resolve::resolve_with(&input, 1, |take| with.each_call(take)).unwrap();
    without.replace_edges(&resolved, &commit, 0).unwrap();
    refresh_graph_views(&without, 0).unwrap();
    (with, without)
}

#[test]
fn facts_about_types_are_in_no_text_for_a_model() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (with, without) = graphs(root.path(), dir.path());

    // The link they lead to is there: two classes have a `convert`.
    let symbols = with.load_resolve_input().unwrap().symbols;
    let found = |name: &str| {
        let is_it = |s: &&SymbolRec| s.qualified_name.ends_with(name);
        symbols.iter().find(is_it).unwrap().id.clone()
    };
    let calls = with
        .edges(&[found(".show")], &[EdgeType::Calls], Direction::Out)
        .unwrap();
    let mapped = calls.iter().find(|e| e.to == found("OrderMapper.convert"));
    assert_eq!(mapped.unwrap().method, method::STATIC);

    for task in [
        "OrderController.show must not load an order twice",
        "who uses OrderMapper convert",
        "mapper OrderStore typed field returns",
    ] {
        let pack = |store: &Store| {
            let pack = evidence_pack(store, task, &PackOptions::default()).unwrap();
            serde_json::to_string(&pack).unwrap()
        };
        assert_eq!(pack(&with), pack(&without), "{task}");
        let hits = |store: &Store| serde_json::to_string(&store.search(task, 20).unwrap()).unwrap();
        assert_eq!(hits(&with), hits(&without), "{task}");
    }
}
