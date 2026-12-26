//! Which labels and relationship types the Cypher of a Python file reads and
//! writes, and what its strings and classes say about the schema of a graph.
//! Every project here is invented.

use super::tests::parse;
use argus_core::schema::{relation_end_of, SchemaOp, SchemaSource};
use argus_core::{described, fact, ParsedFile};

/// Labels and types read and written, in the order of the lines: `r :User
/// @find sure`. A `?` in front is a use that is not literal.
fn uses_of(parsed: &ParsedFile) -> Vec<String> {
    let of_kind = |kind: &str| kind == fact::DB_READ || kind == fact::DB_WRITE;
    let mut found: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| of_kind(&f.kind) && f.detail != fact::BY_OBJECT)
        .collect();
    found.sort_by_key(|f| (f.line, f.kind == fact::DB_READ));
    let shown = found.iter().map(|f| {
        let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
        let guess = if f.literal { "" } else { "?" };
        let way = if f.kind == fact::DB_WRITE { "w" } else { "r" };
        let depends = match f.detail.as_str() {
            "" => "",
            described::SURE => " sure",
            described::COUNTS => " counts",
            other => panic!("{other}"),
        };
        format!("{guess}{way} {} @{}{depends}", f.key, owner.name)
    });
    shown.collect()
}

fn uses(source: &str) -> Vec<String> {
    uses_of(&parse("shop/graph.py", source))
}

/// What a file says about the schema: `migration :User (email) unique(email)`.
fn schema(path: &str, source: &str) -> Vec<String> {
    let parsed = parse(path, source);
    let site = |s: &argus_core::schema::SchemaSite| {
        let source = match s.source {
            SchemaSource::Migration => "migration",
            SchemaSource::Snapshot => "snapshot",
            SchemaSource::Model => "model",
        };
        let sure = if s.certain { "" } else { "?" };
        let owner = parsed.symbols.iter().find(|o| o.id == s.symbol_id).expect("a symbol");
        format!("{source}{sure} {} @{}", op(&s.op), owner.name)
    };
    parsed.schema.iter().map(site).collect()
}

fn op(op: &SchemaOp) -> String {
    match op {
        SchemaOp::CreateTable(t) => {
            let mut parts: Vec<String> = t
                .columns
                .iter()
                .map(|c| {
                    let field = if c.field.is_empty() {
                        String::new()
                    } else {
                        format!("({})", c.field)
                    };
                    let null = match c.nullable {
                        Some(true) => " null",
                        Some(false) => " not null",
                        None => "",
                    };
                    let default = c.default.as_ref().map_or(String::new(), |d| format!(" default {d}"));
                    format!("{}{field} {}{null}{default}", c.name, c.data_type)
                        .trim()
                        .to_string()
                })
                .collect();
            for k in &t.keys {
                if let Some(start) = relation_end_of(k) {
                    let to = k.to.as_ref().map(|to| to.table.clone()).unwrap_or_default();
                    let guess = if k.guessed { "?" } else { "" };
                    parts.push(format!("{} {to}{guess}", if start { "from" } else { "to" }));
                    continue;
                }
                let mut key = format!("{:?}({})", k.kind, k.columns.join(", ")).to_lowercase();
                if !k.method.is_empty() {
                    key += &format!(" using {}", k.method);
                }
                if !k.options.is_empty() {
                    key += &format!(" with {}", k.options);
                }
                parts.push(key);
            }
            let class = if t.type_name.is_empty() {
                String::new()
            } else {
                format!(" = {}", t.type_name)
            };
            let includes = match t.includes.is_empty() {
                true => String::new(),
                false => format!(" includes {}", t.includes.join(", ")),
            };
            let through: Vec<String> = t
                .relations
                .iter()
                .map(|r| format!("{} -> {} via {}", r.field, r.class, r.through))
                .collect();
            let through = match through.is_empty() {
                true => String::new(),
                false => format!(" | {}", through.join(", ")),
            };
            format!("{}{class} ({}){includes}{through}", t.name, parts.join(", "))
        }
        SchemaOp::Mixin { type_name, columns, .. } => {
            let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
            format!("mixin {type_name} ({})", names.join(", "))
        }
        other => format!("{other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

#[test]
fn a_session_of_neo4j_reads_and_writes_what_its_cypher_names() {
    let found = uses(
        r#"
from neo4j import GraphDatabase

FIND_FRIENDS = "MATCH (u:User {name: $name})-[:FRIEND]->(f:User) RETURN f.name"

def find_friends(driver, name):
    with driver.session() as session:
        return session.run(FIND_FRIENDS, name=name).data()

def add_user(driver, name):
    driver.execute_query("CREATE (u:User {name: $name})", name=name)

def _follow(tx, a, b):
    tx.run("""
        MATCH (a:User {name: $a}), (b:User {name: $b})
        MERGE (a)-[:FOLLOWS]->(b)
    """, a=a, b=b)

def follow(driver, a, b):
    with driver.session() as session:
        session.execute_write(_follow, a, b)

def by_label(session, label):
    session.run(f"MATCH (n:{label}) RETURN n")
    session.run(f"MATCH (n:Movie) WHERE n.year = {1999} RETURN n")
"#,
    );
    assert_eq!(
        found,
        [
            // The text of the constant is its own, as with SQL.
            "r :User @FIND_FRIENDS sure",
            "r [:FRIEND] @FIND_FRIENDS sure",
            "?r :User @find_friends sure",
            "?r [:FRIEND] @find_friends sure",
            "w :User @add_user sure",
            "w [:FOLLOWS] @_follow sure",
            "r :User @_follow sure",
            // A label that the program puts in is no label.
            "r :Movie @by_label sure",
        ]
    );
}

#[test]
fn the_libraries_of_graph_databases_run_cypher() {
    for (line, expected) in [
        // neomodel
        ("db.cypher_query('MATCH (p:Person) RETURN p')", "r :Person"),
        // py2neo
        ("graph.run('MATCH (p:Person) RETURN p')", "r :Person"),
        // gqlalchemy
        ("memgraph.execute('CREATE (:Person {name: \"Ann\"})')", "w :Person"),
        ("memgraph.execute_and_fetch('MATCH (p:Person) RETURN p')", "r :Person"),
        // mgclient, kuzu and LadybugDB
        ("cursor.execute('MATCH (p:Person) RETURN p')", "r :Person"),
        (
            "conn.execute('MATCH (p:Person)-[:Knows]->(q) RETURN q')",
            "r :Person, r [:Knows]",
        ),
        // A COPY names its table only where the same text makes it.
        ("conn.execute('COPY Person FROM \"people.csv\"')", ""),
        (
            "conn.execute('CREATE NODE TABLE Person(name STRING, PRIMARY KEY(name)); COPY Person FROM \"people.csv\"')",
            "w :Person",
        ),
        // FalkorDB and LangChain
        ("g.query('MERGE (p:Person {id: 1})')", "w :Person"),
        ("g.ro_query('MATCH (p:Person) RETURN p')", "r :Person"),
        ("graph.query('MATCH (p:Person) RETURN p.name')", "r :Person"),
    ] {
        for library in [
            "import neomodel",
            "from py2neo import Graph",
            "from gqlalchemy import Memgraph",
            "import mgclient",
            "import kuzu",
            "import real_ladybug as lb",
            "from falkordb import FalkorDB",
            "from langchain_neo4j import Neo4jGraph",
            "from langchain_community.graphs import Neo4jGraph",
            "from neo4j_graphrag.retrievers import VectorRetriever",
        ] {
            let found = uses(&format!(
                "{library}\n\ndef use(db, graph, memgraph, cursor, conn, g):\n    {line}\n"
            ));
            let found: Vec<String> = found.iter().map(|f| f.replace(" @use sure", "")).collect();
            assert_eq!(found.join(", "), expected, "{library}: {line}");
        }
    }
}

#[test]
fn sql_stays_sql_beside_cypher() {
    let found = uses(
        r#"
import psycopg
from neo4j import GraphDatabase

def copy_users(cur, session):
    cur.execute("SELECT id, name FROM users WHERE active")
    session.run("UNWIND $rows AS row MERGE (u:User {id: row.id})", rows=[])
    cur.execute("UPDATE users SET synced = true")
"#,
    );
    assert_eq!(
        found,
        ["r users @copy_users", "w :User @copy_users sure", "w users @copy_users"]
    );
}

#[test]
fn english_and_text_that_nothing_runs_give_nothing() {
    let found = uses(
        r#"
from neo4j import GraphDatabase
import logging

PROMPT = "MATCH (m:Movie) RETURN m.title"
EXAMPLES = ["MATCH (p:Person)-[:ACTED_IN]->(m:Movie) RETURN p"]

def explain(session, log):
    log.info("MATCH (n:User) RETURN n")
    session.run("Match the users by their names")
    note = "CREATE (u:Draft)"
    print(note)
    assert "MATCH (x:Checked)" in str(session)
    raise ValueError("MERGE (u:Failed) went wrong")
"#,
    );
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn of_the_methods_with_common_names_only_run_runs_cypher() {
    // A query that a page shows, and a key of a cache, are not run.
    let found = uses(
        r#"
from neo4j import GraphDatabase
import streamlit as st

QUERY = "MATCH (m:Movie) RETURN m"

def page(session, cache):
    st.code(QUERY)
    st.text("MATCH (x:Shown) RETURN x")
    cache.get("MATCH (x:Cached) RETURN x")
    return session.run(QUERY)
"#,
    );
    assert_eq!(found, ["r :Movie @QUERY sure", "?r :Movie @page sure"]);
    let found = uses("def f(cache, graph):\n    cache.get(\"MATCH (x:Cached) RETURN x\")\n    graph.run(\"MATCH (y:Ran) RETURN y\")\n");
    assert_eq!(found, ["?r :Ran @f sure"]);
    let found = schema(
        "shop/setup.py",
        r#"
from neo4j import GraphDatabase

def setup(st, session):
    st.text("CREATE CONSTRAINT FOR (d:Doc) REQUIRE d.id IS UNIQUE")
    session.run("CREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE")
"#,
    );
    assert_eq!(found, ["migration :User (id, unique(id)) @setup"]);
}

#[test]
fn cypher_outside_of_a_file_of_a_driver_is_no_more_than_likely() {
    let found = uses(
        r#"
class Store:
    def __init__(self, graph):
        self.graph = graph

    def names(self):
        return self.graph.run("MATCH (u:User) RETURN u.name")

    def load(self):
        return self.db.execute("MATCH (u:User) RETURN u")
"#,
    );
    assert_eq!(found, ["?r :User @names sure", "r :User @load sure"]);
}

// ---------------------------------------------------------------------------
// Schema in strings
// ---------------------------------------------------------------------------

#[test]
fn constraints_indexes_and_tables_that_code_runs_are_schema() {
    let found = schema(
        "shop/setup.py",
        r#"
import kuzu
from neo4j import GraphDatabase

SCHEMA = [
    "CREATE CONSTRAINT user_email IF NOT EXISTS FOR (u:User) REQUIRE u.email IS UNIQUE",
    "CREATE INDEX ON :User(name)",
]

def setup(session, conn):
    for statement in SCHEMA:
        session.run(statement)
    conn.execute("CREATE NODE TABLE City(name STRING, PRIMARY KEY (name))")
    conn.execute("CREATE (c:City {name: 'Oslo'})")
    if session:
        session.run("CREATE INDEX FOR (m:Movie) ON (m.title)")

def not_run():
    return "CREATE CONSTRAINT FOR (d:Draft) REQUIRE d.id IS UNIQUE"
"#,
    );
    assert_eq!(
        found,
        [
            "migration :User (email, unique(email)) @SCHEMA",
            "migration :User (name, index(name)) @SCHEMA",
            "migration :City (name STRING not null, primary(name)) @setup",
            "migration? :Movie (title, index(title)) @setup",
        ]
    );
    // None of it is SQL.
    let facts = uses_of(&parse(
        "shop/setup.py",
        "from neo4j import GraphDatabase\n\ndef f(session):\n    session.run(\"CREATE INDEX ON :User(name)\")\n",
    ));
    assert_eq!(facts, Vec::<String>::new());
}

#[test]
fn the_constraints_of_memgraph_that_code_runs_are_schema() {
    let found = schema(
        "shop/setup.py",
        r#"
from gqlalchemy import Memgraph

memgraph = Memgraph()

def setup():
    memgraph.execute("CREATE INDEX ON :Person(name);")
    memgraph.execute("CREATE CONSTRAINT ON (n:Person) ASSERT n.id IS UNIQUE;")
    memgraph.execute("CREATE CONSTRAINT ON (n:Person) ASSERT EXISTS (n.name);")
"#,
    );
    assert_eq!(
        found,
        [
            "migration :Person (name, index(name)) @setup",
            "migration :Person (id, unique(id)) @setup",
            "migration :Person (name  not null) @setup",
        ]
    );
}

#[test]
fn the_tables_of_kuzu_are_no_sql_in_a_file_of_kuzu() {
    let found = schema(
        "shop/graph.py",
        r#"
import kuzu

def migrate(conn):
    conn.execute("CREATE NODE TABLE User(name STRING PRIMARY KEY)")
    conn.execute("ALTER TABLE User ADD age INT64")
"#,
    );
    assert_eq!(
        found,
        ["migration :User (name STRING not null, primary(name)) @migrate"]
    );
    // With a library of SQL, SQL is read as before.
    let found = schema(
        "shop/both.py",
        "import kuzu\nimport sqlite3\n\ndef migrate(cur):\n    cur.execute(\"ALTER TABLE users ADD age INT\")\n",
    );
    assert_eq!(found.len(), 1, "{found:?}");
}

// ---------------------------------------------------------------------------
// Classes
// ---------------------------------------------------------------------------

const NEOMODEL: &str = r#"
from neomodel import (StructuredNode, StructuredRel, StringProperty, IntegerProperty,
    UniqueIdProperty, DateTimeProperty, ArrayProperty, FloatProperty, JSONProperty,
    RelationshipTo, RelationshipFrom, Relationship, VectorIndex)

class Named:
    name = StringProperty(required=True, index=True)

class FriendRel(StructuredRel):
    since = DateTimeProperty(default_now=True)

class Person(StructuredNode, Named):
    uid = UniqueIdProperty()
    email = StringProperty(unique_index=True, db_property="mail")
    age = IntegerProperty(default=0)
    tags = ArrayProperty(StringProperty())
    friends = RelationshipTo("Person", "FRIEND", model=FriendRel)
    movies = RelationshipTo("Movie", "ACTED_IN")
    known = Relationship("Person", "KNOWS")

class Movie(StructuredNode):
    __label__ = "Film"
    title = StringProperty(required=True)
    plot = ArrayProperty(FloatProperty(), vector_index=VectorIndex(dimensions=256, similarity_function="cosine"))
    extra = JSONProperty()
    actors = RelationshipFrom("Person", "ACTED_IN")
    studio = RelationshipTo("app.studios.Studio", "MADE_BY")

class Base(StructuredNode):
    __abstract_node__ = True
    created = DateTimeProperty()

class Admin(Person, Base):
    level = IntegerProperty()
"#;

#[test]
fn classes_of_neomodel_are_labels_with_their_properties_and_relationships() {
    assert_eq!(
        schema("shop/models.py", NEOMODEL),
        [
            "model mixin Named (name) @Named",
            "model :Person = Person (name STRING not null, uid STRING null, mail(email) STRING null, age INTEGER null default 0, tags LIST null, index(name), unique(uid), unique(mail)) | friends -> Person via [:FRIEND], movies -> Movie via [:ACTED_IN], known -> Person via [:KNOWS] @Person",
            "model [:FRIEND] = FriendRel (since DATETIME null, from :Person, to :Person) @Person",
            "model [:ACTED_IN] (from :Person, to :Film) @Person",
            "model [:KNOWS] () @Person",
            "model :Film = Movie (title STRING not null, plot LIST null, extra MAP null, index(plot) using vector with dimensions = 256, similarity = cosine) | actors -> Person via [:ACTED_IN], studio -> Studio via [:MADE_BY] @Movie",
            "model [:MADE_BY] (from :Film, to :Studio?) @Movie",
            "model mixin Base (created) @Base",
            "model :Admin = Admin (name STRING not null, uid STRING null, mail(email) STRING null, age INTEGER null default 0, tags LIST null, created DATETIME null, level INTEGER null, index(name), unique(uid), unique(mail)) @Admin",
        ]
    );
}

#[test]
fn a_django_node_is_a_class_of_nodes() {
    let found = schema(
        "library/models.py",
        r#"
from django_neomodel import DjangoNode
from neomodel import StringProperty

class Book(DjangoNode):
    title = StringProperty(unique_index=True)

    class Meta:
        app_label = "library"
"#,
    );
    assert_eq!(found, ["model :Book = Book (title STRING null, unique(title)) @Book"]);
}

#[test]
fn classes_of_gqlalchemy_are_labels_and_relationship_types() {
    let found = schema(
        "shop/models.py",
        r#"
from typing import Optional
from gqlalchemy import Memgraph, Node, Relationship, Field

db = Memgraph()

class User(Node, label="Member"):
    id: str = Field(index=True, unique=True, db=db)
    name: Optional[str] = Field(exists=True, db=db)
    age: int | None = None

class Friend(Relationship, type="FRIENDS"):
    since: int
    label: str = "close"

class Streamer(User):
    followers: int = 0
"#,
    );
    assert_eq!(
        found,
        [
            "model :Member = User (id STRING not null, name STRING not null, age INTEGER null default None, unique(id), index(id)) @User",
            "model [:FRIENDS] = Friend (since INTEGER not null, label STRING not null default \"close\") @Friend",
            "model :Streamer = Streamer (id STRING not null, name STRING not null, age INTEGER null default None, followers INTEGER not null default 0, unique(id), index(id)) @Streamer",
        ]
    );
}

#[test]
fn classes_of_the_same_names_without_the_libraries_are_no_labels() {
    let found = schema(
        "shop/plain.py",
        r#"
class Node:
    pass

class User(Node):
    name = StringProperty()

class Friend(Relationship):
    since: int
"#,
    );
    assert_eq!(found, Vec::<String>::new());
}

/// Each read and write of the label of a class as `line owner kind class`, with
/// a `?` behind a guess.
fn by_object(p: &ParsedFile) -> Vec<String> {
    let facts = p.facts.iter().filter(|f| f.detail == fact::BY_OBJECT);
    let mut found: Vec<(i64, String)> = facts
        .map(|f| {
            let owner = p.symbols.iter().find(|s| s.id == f.symbol_id).unwrap();
            let guess = if f.literal { "" } else { " ?" };
            (
                f.line,
                format!("{} {} {} {}{guess}", f.line, owner.name, f.kind, f.target),
            )
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, text)| text).collect()
}

#[test]
fn calls_on_classes_of_neomodel_read_and_write_their_labels() {
    let src = r#"from neomodel import db
from app.models import Person, Movie

def find(name):
    return Person.nodes.get(name=name)

def search(word):
    return list(Movie.nodes.filter(title__icontains=word).order_by("title"))

def add(name):
    Person(name=name).save()
    Movie.create({"title": name})
    Person.get_or_create({"name": name})

def forget(name):
    person = Person.nodes.get_or_none(name=name)
    person.delete()
"#;
    assert_eq!(
        by_object(&parse("app/views.py", src)),
        [
            "5 find db_read Person",
            "8 search db_read Movie",
            "11 add db_write Person",
            "12 add db_write Movie",
            "13 add db_read Person",
            "13 add db_write Person",
            "16 forget db_read Person",
            "17 forget db_write Person ?",
        ]
    );
    // A file of views imports the classes and not neomodel.
    let views = r#"from app.models import Person

def people():
    return Person.nodes.all()

def add(name):
    Person(name=name).save()
    Person.create({"name": name})
"#;
    assert_eq!(
        by_object(&parse("app/views.py", views)),
        [
            "4 people db_read Person",
            "7 add db_write Person",
            "8 add db_write Person"
        ]
    );
    // The classes of neomodel for `await`.
    let awaited = r#"from app.models import Person

async def people():
    found = await Person.nodes.get(name="Ann")
    await Person(name="Bob").save()
    return found
"#;
    assert_eq!(
        by_object(&parse("app/views.py", awaited)),
        ["4 people db_read Person", "5 people db_write Person"]
    );
    // Beside a library of SQL these are read as before.
    let django = "from django.db import transaction\nfrom app.models import Plant\n\ndef add():\n    Plant(name=\"x\").save()\n    Plant.create(name=\"y\")\n";
    assert_eq!(by_object(&parse("app/views.py", django)), Vec::<String>::new());
    // `nodes` of a graph of networkx, and of a class of SQLAlchemy, is no class of nodes.
    let plain = "import networkx\n\ndef f(G, graph):\n    return G.nodes.get(1), graph.nodes.get(2)\n";
    assert_eq!(by_object(&parse("app/plain.py", plain)), Vec::<String>::new());
    let alchemy = "from sqlalchemy.orm import Session\n\ndef f(s: Session):\n    s.query(Tree).filter(Tree.nodes.any())\n    return Tree.nodes.get(1)\n";
    assert_eq!(by_object(&parse("app/alchemy.py", alchemy)), Vec::<String>::new());
}

#[test]
fn calls_on_classes_of_gqlalchemy_read_and_write_their_labels() {
    let src = r#"from gqlalchemy import Memgraph
from app.models import User

memgraph = Memgraph()

def store(name):
    User(name=name).save(memgraph)
    memgraph.save_node(User(name=name))

def load(name):
    return User(name=name).load(db=memgraph)
"#;
    assert_eq!(
        by_object(&parse("app/store.py", src)),
        ["7 store db_write User", "8 store db_write User", "11 load db_read User"]
    );
}
