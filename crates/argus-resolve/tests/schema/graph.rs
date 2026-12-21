//! Labels and relationship types of a graph database, and the extensions of a
//! database.

use crate::support::*;
use argus_core::schema::{relation_end, relation_end_of, ColumnDef, Key, KeyKind, SchemaOp, TableDef};

/// A label or type with properties, as the reader of Cypher gives it.
fn graph(name: &str, written: &[&str]) -> SchemaOp {
    create(name, written)
}

fn not_null(name: &str) -> ColumnDef {
    ColumnDef {
        nullable: Some(false),
        ..column(name)
    }
}

#[test]
fn each_statement_about_a_label_adds_to_it() {
    let mut f = Files::new();
    f.migration("m/V1__users.cypher", graph(":User", &["id"]));
    f.migration("m/V1__users.cypher", graph(":User", &["name STRING"]));
    f.migration(
        "m/V2__keys.cypher",
        SchemaOp::CreateTable(TableDef {
            name: ":User".into(),
            columns: vec![not_null("id"), column("name")],
            keys: vec![key(KeyKind::Unique, "user_id", &["id"])],
            ..TableDef::default()
        }),
    );
    // Saying the same again changes nothing.
    f.migration("m/V3__again.cypher", graph(":User", &["name"]));
    let db = f.only();
    assert_eq!(table_names(&db), [":User"]);
    let t = table_of(&db, ":User");
    assert!(t.certain);
    assert_eq!(names(t), ["id", "name"]);
    assert_eq!(column_of(t, "id").nullable, Some(false));
    assert_eq!(column_of(t, "name").data_type, "STRING");
    assert_eq!(t.keys.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["user_id"]);
    assert_eq!((t.place.file.as_str(), t.place.line), ("m/V1__users.cypher", 1));
    assert_eq!(changes(t), ["m/V1__users.cypher:11", "m/V2__keys.cypher:1"]);
}

#[test]
fn a_relationship_type_refers_to_the_labels_it_joins() {
    let mut f = Files::new();
    f.migration("m/V1.cypher", graph(":User", &["id"]));
    f.migration(
        "m/V1.cypher",
        SchemaOp::CreateTable(TableDef {
            name: "[:FOLLOWS]".into(),
            columns: columns(&["since INTEGER"]),
            keys: vec![relation_end(true, ":User"), relation_end(false, ":User")],
            ..TableDef::default()
        }),
    );
    let db = f.only();
    let t = table_of(&db, "[:FOLLOWS]");
    let ends: Vec<(Option<bool>, String)> = t
        .keys
        .iter()
        .map(|k| {
            (
                relation_end_of(k),
                k.to.as_ref().map(|to| to.table.clone()).unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(ends, [(Some(true), ":User".into()), (Some(false), ":User".into())]);
}

#[test]
fn a_label_never_meets_a_table_of_sql() {
    let mut f = Files::new();
    f.migration("m/0001.sql", create("users", &["id"]));
    f.migration("m/0002.sql", create("user", &["id"]));
    f.migration("m/0003.cypher", graph(":User", &["name"]));
    f.migration("m/0004.cypher", graph(":users", &["name"]));
    f.migration("m/0005.sql", drop_table("users"));
    f.migration("m/0006.sql", add("user", "age int"));
    let db = f.only();
    assert_eq!(table_names(&db), [":User", ":users", "user"]);
    assert_eq!(names(table_of(&db, ":User")), ["name"]);
    assert_eq!(names(table_of(&db, "user")), ["id", "age"]);
    assert!(table_of(&db, ":User").certain && table_of(&db, ":users").certain);
}

#[test]
fn a_label_is_no_table_of_a_class() {
    let mut f = Files::new();
    f.model("app/models.py", class("User", "user", &["id"], &[]));
    f.model("app/models.py", class("Profile", "profile", &["id"], &[]));
    f.migration("graph/V1.cypher", graph(":User_Profile", &["id"]));
    f.migration("graph/V2.cypher", add(":User", "nick"));
    let schema = f.schema();
    let graph = schema
        .databases
        .iter()
        .find(|d| d.tables.iter().any(|t| t.name == ":User_Profile"));
    let graph = graph.expect("the database of the graph");
    let t = table_of(graph, ":User");
    // Nothing created it, so it is not certain.
    assert!(!t.certain);
    for db in &schema.databases {
        for table in &db.tables {
            if !table.name.starts_with(':') {
                assert_eq!(names(table), ["id"], "{}", table.name);
            }
        }
    }
}

#[test]
fn extensions_are_kept_in_the_order_they_came() {
    let ext = |name: &str| SchemaOp::CreateExtension {
        name: name.into(),
        schema: String::new(),
    };
    let mut f = Files::new();
    f.migration("m/0001.sql", ext("vector"));
    f.migration(
        "m/0002.sql",
        SchemaOp::CreateExtension {
            name: "pg_trgm".into(),
            schema: "extensions".into(),
        },
    );
    f.migration("m/0003.sql", SchemaOp::DropExtension { name: "vector".into() });
    f.migration("m/0004.sql", ext("VECTOR"));
    // Twice is once.
    f.migration("m/0005.sql", ext("vector"));
    // One that may not run is left out.
    f.migration("m/0006.sql", ext("postgis")).certain = false;
    let db = f.only();
    assert!(db.tables.is_empty());
    let found: Vec<(&str, &str, &str, i64)> = db
        .extensions
        .iter()
        .map(|e| (e.name.as_str(), e.schema.as_str(), e.file.as_str(), e.line))
        .collect();
    assert_eq!(
        found,
        [
            ("pg_trgm", "extensions", "m/0002.sql", 1),
            ("VECTOR", "", "m/0004.sql", 1)
        ]
    );
}

#[test]
fn an_index_said_twice_keeps_what_each_says() {
    let mut f = Files::new();
    f.migration("m/0001.sql", create("items", &["id", "embedding vector(3)"]));
    f.migration(
        "m/0002.sql",
        SchemaOp::AddKey {
            table: "items".into(),
            key: index("items_embedding", &["embedding"]),
        },
    );
    // The same index, named the same, says more.
    let mut hnsw = index("items_embedding", &["embedding"]);
    hnsw.method = "hnsw".into();
    hnsw.ops = vec!["vector_cosine_ops".into()];
    hnsw.options = "m = 16".into();
    f.migration(
        "m/0003.sql",
        SchemaOp::AddKey {
            table: "items".into(),
            key: hnsw.clone(),
        },
    );
    // Another one over the same column.
    let mut other = hnsw.clone();
    other.name = String::new();
    other.method = "ivfflat".into();
    f.migration(
        "m/0004.sql",
        SchemaOp::AddKey {
            table: "items".into(),
            key: other,
        },
    );
    let db = f.only();
    let keys = &table_of(&db, "items").keys;
    let found: Vec<(&str, &str, &str)> = keys
        .iter()
        .map(|k| (k.name.as_str(), k.method.as_str(), k.options.as_str()))
        .collect();
    assert_eq!(
        found,
        [("items_embedding", "hnsw", "m = 16"), ("", "ivfflat", "m = 16")]
    );
    assert_eq!(keys[0].ops, ["vector_cosine_ops"]);
}

/// `DROP CONSTRAINT ON ()-[r:LIKED]-() ASSERT exists(r.day)` of Neo4j 4 drops a
/// key of the relationship type, and makes no label.
#[test]
fn a_nameless_drop_on_a_type_makes_no_label() {
    let mut f = Files::new();
    f.migration("g/V1.cypher", create("[:LIKED]", &["day"]));
    f.migration(
        "g/V2.cypher",
        SchemaOp::DropKey {
            table: "[:LIKED]".into(),
            name: String::new(),
        },
    );
    let db = f.only();
    assert_eq!(table_names(&db), ["[:LIKED]"]);
}

/// `CREATE FULLTEXT INDEX titles FOR (n:Movie|Book) ON EACH [n.title]` is a key
/// of each label with one name; `DROP INDEX titles` drops it from both.
#[test]
fn dropping_an_index_of_two_labels_drops_it_from_both() {
    let mut f = Files::new();
    let mut fulltext = index("titles", &["title"]);
    fulltext.method = "fulltext".into();
    f.migration("g/V1.cypher", create_with(":Movie", &["title"], vec![fulltext.clone()]));
    f.migration("g/V1.cypher", create_with(":Book", &["title"], vec![fulltext]));
    f.migration(
        "g/V2.cypher",
        SchemaOp::DropKey {
            table: String::new(),
            name: "titles".into(),
        },
    );
    let db = f.only();
    for label in [":Movie", ":Book"] {
        let t = table_of(&db, label);
        assert!(t.keys.is_empty(), "{label}: {:?}", t.keys);
        assert!(t.certain, "{label} is no longer certain");
    }
}

/// A name of a key on two tables of SQL is still not known for sure.
#[test]
fn dropping_a_name_of_two_sql_tables_drops_neither() {
    let mut f = Files::new();
    f.migration(
        "m/0001.sql",
        create_with("a.items", &["title"], vec![index("titles", &["title"])]),
    );
    f.migration(
        "m/0001.sql",
        create_with("b.items", &["title"], vec![index("titles", &["title"])]),
    );
    f.migration(
        "m/0002.sql",
        SchemaOp::DropKey {
            table: String::new(),
            name: "titles".into(),
        },
    );
    let db = f.only();
    for name in ["a.items", "b.items"] {
        let t = table_of(&db, name);
        assert_eq!(t.keys.len(), 1, "{name}: {:?}", t.keys);
        assert!(!t.certain, "{name} is certain");
    }
}

/// Neo4j allows several node keys on one label.
#[test]
fn a_label_keeps_each_of_its_node_keys() {
    let mut f = Files::new();
    f.migration(
        "g/V1.cypher",
        create_with(":User", &["id"], vec![key(KeyKind::Primary, "user_id", &["id"])]),
    );
    f.migration(
        "g/V2.cypher",
        create_with(
            ":User",
            &["email"],
            vec![key(KeyKind::Primary, "user_email", &["email"])],
        ),
    );
    let db = f.only();
    let t = table_of(&db, ":User");
    let found: Vec<&str> = t.keys.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(found, ["user_id", "user_email"]);
    assert!(t.certain);
}

/// Labels are told apart by their case, so `:User` and `:user` are two, in any
/// order of the sites.
#[test]
fn labels_that_differ_in_case_are_two() {
    let mut f = Files::new();
    f.migration("g/V1.cypher", create(":user", &["name"]));
    f.migration("g/V1.cypher", create(":User", &["id"]));
    f.migration("g/V2.cypher", create(":USER", &["x"]));
    let found = argus_resolve::schema(&f.files, &f.sites);
    let mut sites = f.sites.clone();
    sites.reverse();
    let reversed = argus_resolve::schema(&f.files, &sites);
    assert_eq!(found, reversed, "the order of the sites changes the result");
    let db = f.only();
    assert_eq!(table_names(&db), [":user", ":User", ":USER"]);
}

/// A type whose end label nothing describes gives no table for it.
#[test]
fn an_end_that_nothing_describes_is_no_table() {
    let mut f = Files::new();
    f.migration(
        "g/V1.cypher",
        SchemaOp::CreateTable(TableDef {
            name: "[:OWNS]".into(),
            keys: vec![relation_end(true, ":Person"), relation_end(false, ":Car")],
            ..TableDef::default()
        }),
    );
    let db = f.only();
    assert_eq!(table_names(&db), ["[:OWNS]"]);
}

/// A label with a dot in its name has no schema in front.
#[test]
fn a_label_with_dots_is_one_name() {
    let mut f = Files::new();
    f.migration("db/0001.sql", create("shop.order", &["id"]));
    f.migration("db/0002.cypher", create(":shop.Order", &["total"]));
    f.migration("db/0003.cypher", create(":shop.Order", &["note"]));
    let db = f.only();
    assert_eq!(table_names(&db), [":shop.Order", "shop.order"]);
    assert_eq!(names(table_of(&db, ":shop.Order")), ["total", "note"]);
    assert_eq!(names(table_of(&db, "shop.order")), ["id"]);
}

/// PostgreSQL keeps `CREATE INDEX ON items (embedding)` and `CREATE INDEX ON
/// items USING hnsw (embedding vector_cosine_ops)` as two indexes.
#[test]
fn a_plain_index_and_an_hnsw_index_without_names_are_two() {
    let mut f = Files::new();
    f.migration("m/0001.sql", create("items", &["id", "embedding vector(3)"]));
    let add = |key| SchemaOp::AddKey {
        table: "items".into(),
        key,
    };
    f.migration("m/0002.sql", add(index("", &["embedding"])));
    let mut hnsw = index("", &["embedding"]);
    hnsw.method = "hnsw".into();
    hnsw.ops = vec!["vector_cosine_ops".into()];
    f.migration("m/0003.sql", add(hnsw.clone()));
    // The same one again is no third.
    f.migration("m/0004.sql", add(hnsw));
    let db = f.only();
    let methods: Vec<&str> = table_of(&db, "items").keys.iter().map(|k| k.method.as_str()).collect();
    assert_eq!(methods, ["", "hnsw"]);
}

/// The key of a relationship type to the node of a class in another file, as
/// the reader of Java gives it when it cannot tell what that class stands for.
fn end_by_class(start: bool, class: &str) -> Key {
    let mut key = relation_end(start, class);
    if let Some(to) = key.to.as_mut() {
        to.table = class.to_string();
        to.by_type = true;
    }
    key.guessed = true;
    key
}

fn relation(name: &str, type_name: &str, written: &[&str], keys: Vec<Key>, includes: &[&str]) -> SchemaOp {
    SchemaOp::CreateTable(TableDef {
        name: name.into(),
        type_name: type_name.into(),
        columns: columns(written),
        keys,
        includes: includes.iter().map(|i| i.to_string()).collect(),
        ..TableDef::default()
    })
}

/// The keys of a table as `name -> table`, in the order of their names.
fn ends(t: &argus_core::schema::Table) -> Vec<String> {
    let mut found: Vec<String> = t
        .keys
        .iter()
        .map(|k| {
            let to =
                k.to.as_ref()
                    .map(|to| (to.table.as_str(), to.by_type))
                    .unwrap_or_default();
            format!(
                "{} -> {}{}{}",
                k.name,
                if to.1 { "class " } else { "" },
                to.0,
                if k.guessed { " ?" } else { "" }
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn the_class_of_a_relationship_type_is_no_node_at_its_end() {
    // OGM: a node class names the class of a relationship type, which is in
    // another file and says the type itself.
    let mut f = Files::new();
    f.model("src/shop/Actor.java", class("Actor", ":Actor", &["name"], &[]));
    let from_actor = vec![relation_end(true, ":Actor"), end_by_class(false, "Role")];
    f.model(
        "src/shop/Actor.java",
        relation("[:ACTED_IN]", "", &[], from_actor, &["Role"]),
    );
    f.model("src/shop/Film.java", class("Film", ":Movie", &["title"], &[]));
    let of_role = vec![end_by_class(true, "Actor"), end_by_class(false, "Film")];
    f.model(
        "src/shop/Role.java",
        relation("[:ACTED_IN]", "Role", &["part"], of_role, &[]),
    );
    let db = f.only();
    let t = table_of(&db, "[:ACTED_IN]");
    assert!(t.certain);
    assert_eq!(names(t), ["part"]);
    assert_eq!(ends(t), ["end :Film -> :Movie ?", "start :Actor -> :Actor"]);
}

#[test]
fn the_class_of_the_properties_of_a_relationship_gives_its_other_end() {
    // Spring Data Neo4j: `@Relationship(type = "ACTED_IN", direction = INCOMING)
    // List<Roles>` on `Movie`, with `@TargetNode Person` in `Roles`.
    let mut f = Files::new();
    f.model("src/shop/Person.java", class("Person", ":Person", &["name"], &[]));
    f.model("src/shop/Movie.java", class("Movie", ":Movie", &["title"], &[]));
    let from_movie = vec![end_by_class(true, "Roles"), relation_end(false, ":Movie")];
    f.model(
        "src/shop/Movie.java",
        relation("[:ACTED_IN]", "", &[], from_movie, &["Roles"]),
    );
    f.model(
        "src/shop/Roles.java",
        SchemaOp::Mixin {
            type_name: "Roles".into(),
            columns: columns(&["roles"]),
            keys: vec![end_by_class(false, "Person")],
            includes: Vec::new(),
            relations: Vec::new(),
        },
    );
    // A class of plain properties still gives them.
    f.model("src/shop/Base.java", mixin("Base", &["since"], &[]));
    let from_person = vec![relation_end(true, ":Person"), end_by_class(false, "Movie")];
    f.model(
        "src/shop/Person.java",
        relation("[:LIKES]", "", &[], from_person, &["Movie", "Base"]),
    );
    let db = f.only();
    let t = table_of(&db, "[:ACTED_IN]");
    assert!(t.certain);
    assert_eq!(names(t), ["roles"]);
    assert_eq!(ends(t), ["end :Movie -> :Movie", "start :Person -> :Person ?"]);
    let t = table_of(&db, "[:LIKES]");
    assert_eq!(names(t), ["since"]);
    assert_eq!(ends(t), ["end :Movie -> :Movie ?", "start :Person -> :Person"]);
}

#[test]
fn both_ends_say_their_relationship_type_and_it_stays_certain() {
    // `Person` names `[:ACTED_IN]` to the class `Movie` of another file, and
    // `Movie` names it from the class `Person`: each knows its own label.
    let mut f = Files::new();
    f.model("src/shop/Person.java", class("Person", ":Person", &["name"], &[]));
    let from_person = vec![relation_end(true, ":Person"), end_by_class(false, "Movie")];
    f.model(
        "src/shop/Person.java",
        relation("[:ACTED_IN]", "", &[], from_person, &["Movie"]),
    );
    f.model("src/shop/Movie.java", class("Movie", ":Film", &["title"], &[]));
    let from_movie = vec![end_by_class(true, "Person"), relation_end(false, ":Film")];
    f.model(
        "src/shop/Movie.java",
        relation("[:ACTED_IN]", "", &[], from_movie, &["Person"]),
    );
    let db = f.only();
    let t = table_of(&db, "[:ACTED_IN]");
    assert!(t.certain);
    assert_eq!(
        ends(t),
        [
            "end :Film -> :Film",
            "end :Movie -> :Film ?",
            "start :Person -> :Person"
        ]
    );
}
