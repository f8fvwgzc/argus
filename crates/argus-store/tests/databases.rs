//! The databases the files describe: what `replace_edges` is given is what
//! `schema` reads back, and a table is a node that knows its database.

mod common;

use argus_core::schema::{relation_end, Database, Extension, Key, KeyKind, Schema, SchemaSource, Table};
use argus_core::{file_id, method, table_id, table_id_in, Direction, EdgeType, NodeLabel, NodeRec, Resolved};
use argus_store::{GraphStore, Store};
use common::*;

/// Two databases with a table of the same name, one without any table, and
/// orders that are not those of the alphabet.
fn several() -> Resolved {
    schema_of(vec![
        database(
            "shop/db",
            SchemaSource::Migration,
            vec![
                described("zebras", 3),
                described("Orders", 20),
                described("auth.users", 2),
            ],
        ),
        database("shop/db", SchemaSource::Model, vec![described("Orders", 4)]),
        database("", SchemaSource::Snapshot, vec![]),
    ])
}

fn table_node(database: &Database, name: &str) -> NodeRec {
    NodeRec {
        file_path: format!("db/{name}.sql"),
        start_line: 1,
        end_line: 1,
        ..NodeRec::bare(
            &table_id_in(&database.id(), name),
            NodeLabel::DbTable,
            name,
            name,
            &database.id(),
        )
    }
}

/// The inner ids of the rows of a table: another id is another row.
fn row_ids(store: &Store, table: &str) -> Vec<String> {
    let text = store
        .raw(&format!("MATCH (n:{table}) RETURN n.id, id(n) ORDER BY n.id;"))
        .unwrap();
    text.lines().skip(1).map(str::to_string).collect()
}

#[test]
fn a_schema_is_read_back_exactly_as_it_was_written() {
    let (dir, store) = open();
    assert_eq!(store.schema().unwrap(), Schema::default());

    let resolved = several();
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    assert_eq!(store.schema().unwrap(), resolved.schema);
    assert_eq!(stat(&store, "tables"), 4);

    // Also by another process, later.
    drop(store);
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    assert_eq!(store.schema().unwrap(), resolved.schema);
}

#[test]
fn extensions_index_methods_and_graph_tables_are_read_back_exactly() {
    let (_dir, store) = open();
    let mut items = described("items", 2);
    items.keys.push(Key {
        kind: KeyKind::Index,
        name: "items_embedding_hnsw".to_string(),
        columns: vec!["embedding".to_string()],
        method: "hnsw".to_string(),
        ops: vec!["vector_cosine_ops".to_string()],
        options: "m = 16, ef_construction = 64".to_string(),
        ..Key::default()
    });
    let mut follows = described("[:FOLLOWS]", 1);
    follows.keys = vec![relation_end(true, ":User"), relation_end(false, ":User")];
    let mut with_extensions = database("shop/db", SchemaSource::Migration, vec![items]);
    with_extensions.extensions = vec![
        Extension {
            name: "vector".to_string(),
            schema: "extensions".to_string(),
            file: "db/1.sql".to_string(),
            line: 3,
        },
        Extension {
            name: "pg_trgm".to_string(),
            file: "db/2.sql".to_string(),
            line: 1,
            ..Extension::default()
        },
    ];
    let graph = database("graph", SchemaSource::Migration, vec![described(":User", 2), follows]);
    // Only extensions, and no table.
    let mut bare = database("bare", SchemaSource::Snapshot, vec![]);
    bare.extensions = vec![Extension {
        name: "postgis".to_string(),
        ..Extension::default()
    }];
    let resolved = schema_of(vec![with_extensions, graph, bare]);
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    assert_eq!(store.schema().unwrap(), resolved.schema);
}

#[test]
fn eighty_five_tables_of_forty_columns_are_read_back_exactly() {
    let (_dir, store) = open();
    let tables: Vec<Table> = (0..85).map(|i| described(&format!("table_{i}"), 40)).collect();
    let resolved = schema_of(vec![database("db", SchemaSource::Migration, tables)]);
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    assert_eq!(store.schema().unwrap(), resolved.schema);
    assert_eq!(resolved.schema.databases[0].tables.len(), 85);
}

/// A table generated with thousands of columns, and a comment of a megabyte:
/// no length of a text may cut the definition off.
#[test]
fn a_very_long_definition_is_kept_whole() {
    let (_dir, store) = open();
    let mut wide = described("wide", 4000);
    wide.comment = "中 \"x\" ".repeat(150_000);
    let resolved = schema_of(vec![database("db", SchemaSource::Snapshot, vec![wide])]);
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    assert!(store.schema().unwrap() == resolved.schema);
}

#[test]
fn a_described_table_is_a_node_of_its_database() {
    let (_dir, store) = open();
    let mut resolved = several();
    let (migrations, models) = (&resolved.schema.databases[0], &resolved.schema.databases[1]);
    let expected = [
        table_node(migrations, "Orders"),
        table_node(migrations, "auth.users"),
        table_node(migrations, "zebras"),
        table_node(models, "Orders"),
    ];
    assert_eq!(expected[0].kind, "migrations:shop/db");

    // Nobody gave a node for any of them.
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    let by_id = |nodes: &[NodeRec]| {
        let mut nodes = nodes.to_vec();
        nodes.sort_by(|a, b| a.id.cmp(&b.id));
        nodes
    };
    let stored = store.nodes_by_label(NodeLabel::DbTable, 100).unwrap();
    assert_eq!(by_id(&stored), by_id(&expected));
    assert_eq!(store.nodes(&[expected[0].id.clone()]).unwrap(), expected[..1]);

    // With a node from the resolver, that one is written, once, and the
    // definition with it. One that only code names belongs to no database.
    let given = NodeRec {
        service: "shop".to_string(),
        start_line: 4,
        end_line: 9,
        ..expected[0].clone()
    };
    let named = table("letters");
    resolved.nodes = vec![named.clone(), given.clone(), given.clone()];
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    assert_eq!(stat(&store, "tables"), 5);
    assert_eq!(store.nodes(std::slice::from_ref(&given.id)).unwrap(), [given]);
    assert_eq!(store.nodes(&[table_id("letters")]).unwrap(), [named]);
    assert_eq!(store.schema().unwrap(), resolved.schema);
}

#[test]
fn another_schema_takes_the_place_of_the_old_one() {
    let (_dir, store) = open();
    let mut resolved = several();
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();

    // One column more, one table less, one database less, another order.
    let databases = &mut resolved.schema.databases;
    databases.remove(2);
    databases.swap(0, 1);
    databases[1].tables.remove(0);
    databases[1].tables[0].columns.push(column("note", "text", 40));
    databases[0].unread.clear();
    store.replace_edges(&resolved, COMMIT, NOW + 1).unwrap();
    assert_eq!(store.schema().unwrap(), resolved.schema);
    assert_eq!(stat(&store, "tables"), 3);

    store.replace_edges(&Resolved::default(), COMMIT, NOW + 2).unwrap();
    assert_eq!(store.schema().unwrap(), Schema::default());
    assert_eq!(stat(&store, "tables"), 0);
}

/// LadybugDB does not use the place of a deleted row again, and the graph is
/// resolved after every edited file: what stays the same has to stay where it is.
#[test]
fn a_table_that_did_not_change_is_not_written_again() {
    let (_dir, store) = open();
    let mut resolved = several();
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    let (tables, databases) = (row_ids(&store, "DbTable"), row_ids(&store, "DbSchema"));
    assert_eq!((tables.len(), databases.len()), (4, 3));
    store.replace_edges(&resolved, COMMIT, NOW + 1).unwrap();
    assert_eq!(row_ids(&store, "DbTable"), tables);
    assert_eq!(row_ids(&store, "DbSchema"), databases);

    resolved.schema.databases[0].tables[0].certain ^= true;
    store.replace_edges(&resolved, COMMIT, NOW + 2).unwrap();
    let now = row_ids(&store, "DbTable");
    assert_eq!(now.iter().filter(|r| tables.contains(r)).count(), 3);
    assert_eq!(now.len(), 4);
    assert_eq!(store.schema().unwrap(), resolved.schema);
}

/// The resolver makes the names of one database differ. If it ever does not,
/// an index run must not fail for it.
#[test]
fn the_first_of_two_with_one_name_is_kept() {
    let (_dir, store) = open();
    let tables = vec![described("orders", 2), described("ORDERS", 5)];
    let databases = vec![
        database("db", SchemaSource::Migration, tables.clone()),
        database("db", SchemaSource::Migration, vec![described("orders", 7)]),
    ];
    store.replace_edges(&schema_of(databases), COMMIT, NOW).unwrap();
    let kept = vec![database("db", SchemaSource::Migration, tables[..1].to_vec())];
    assert_eq!(store.schema().unwrap(), Schema { databases: kept });
}

#[test]
fn a_reference_is_an_edge_between_two_tables() {
    let (_dir, store) = open();
    let mut resolved = several();
    let of = resolved.schema.databases[0].id();
    let (orders, users) = (table_id_in(&of, "orders"), table_id_in(&of, "auth.users"));
    let refers = edge(
        &orders,
        &users,
        EdgeType::RefersTo,
        0.95,
        method::STATIC,
        "db/Orders.sql",
        3,
        3,
    );
    // Nothing but a table refers to a table.
    let wrong = edge(
        &file_id("a.sql"),
        &users,
        EdgeType::RefersTo,
        0.95,
        method::STATIC,
        "a.sql",
        1,
        1,
    );
    resolved.edges = vec![refers.clone(), wrong];
    store.replace_edges(&resolved, COMMIT, NOW).unwrap();
    assert_eq!(store.last_skipped_edges(), 1);
    assert_eq!(stat(&store, "refers_to_static"), 1);
    let read = |id: &String, direction| {
        store
            .edges(std::slice::from_ref(id), &[EdgeType::RefersTo], direction)
            .unwrap()
    };
    assert_eq!(read(&orders, Direction::Out), std::slice::from_ref(&refers));
    assert_eq!(read(&users, Direction::In), [refers]);
    assert!(read(&users, Direction::Out).is_empty());

    // Gone with the next run that does not find it.
    resolved.edges.clear();
    store.replace_edges(&resolved, COMMIT, NOW + 1).unwrap();
    assert!(read(&orders, Direction::Out).is_empty());
    assert_eq!(store.schema().unwrap(), resolved.schema);
}

/// A schema that lost something without a word would be read as "there is no
/// such table".
#[test]
fn what_cannot_be_read_back_is_an_error_that_says_what_to_do() {
    for damage in [
        "MATCH (t:DbTable) WHERE t.name = 'zebras' SET t.def = '{';",
        "MATCH (t:DbTable) WHERE t.name = 'zebras' DELETE t;",
        "MATCH (d:DbSchema) WHERE d.seq = 1 SET d.unread = '';",
    ] {
        let (_dir, store) = open();
        store.replace_edges(&several(), COMMIT, NOW).unwrap();
        store.raw(damage).unwrap();
        let error = format!("{:#}", store.schema().unwrap_err());
        assert!(error.contains("`argus index --force` builds it again"), "{error}");
        // The connection is as good as before, and so is the next run.
        store.replace_edges(&several(), COMMIT, NOW).unwrap();
        assert_eq!(store.schema().unwrap(), several().schema);
    }
    let (_dir, store) = open();
    store.insert_parsed(fixture().get(REPO_PY), COMMIT, NOW).unwrap();
    store.raw("MATCH (x:SchemaSite) SET x.op = '{}';").unwrap();
    let error = format!("{:#}", store.load_resolve_input().unwrap_err());
    assert!(error.contains(REPO_PY) && error.contains("--force"), "{error}");
}
