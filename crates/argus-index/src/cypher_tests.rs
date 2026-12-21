use super::*;
use argus_core::schema::relation_end_of;

/// The uses of a query, `:User` for a read and `:User!` for a write.
fn uses(text: &str) -> Vec<String> {
    let mark = |(name, write): (String, bool)| if write { format!("{name}!") } else { name };
    cypher_uses(text).into_iter().map(mark).collect()
}

/// What a script says, one line each, with the line it stands on.
fn schema(text: &str) -> Vec<String> {
    cypher_schema(text)
        .into_iter()
        .map(|(op, line)| format!("{line}: {}", show(&op)))
        .collect()
}

fn show(op: &SchemaOp) -> String {
    match op {
        SchemaOp::CreateTable(t) => {
            let mut parts: Vec<String> = t.columns.iter().map(column).collect();
            parts.extend(t.keys.iter().map(key));
            let missing = if t.if_missing { " if missing" } else { "" };
            let comment = if t.comment.is_empty() {
                String::new()
            } else {
                format!(" -- {}", t.comment)
            };
            format!("{}{missing} ({}){comment}", t.name, parts.join(", "))
        }
        SchemaOp::DropTable { table } => format!("drop {table}"),
        SchemaOp::RenameTable { table, to } => format!("rename {table} to {to}"),
        SchemaOp::AddColumn { table, column: c } => format!("{table} add {}", column(c)),
        SchemaOp::DropColumn { table, column } => format!("{table} drop {column}"),
        SchemaOp::RenameColumn { table, column, to } => format!("{table} rename {column} to {to}"),
        SchemaOp::DropKey { table, name } => format!("{table} drop key {name}"),
        SchemaOp::Unread { table, why } => format!("unread {table}: {why}"),
        other => format!("{other:?}"),
    }
}

fn column(c: &ColumnDef) -> String {
    let mut out = c.name.clone();
    if !c.data_type.is_empty() {
        out += &format!(" {}", c.data_type);
    }
    match c.nullable {
        Some(false) => out += " not null",
        Some(true) => out += " null",
        None => {}
    }
    if let Some(default) = &c.default {
        out += &format!(" default {default}");
    }
    out
}

fn key(k: &Key) -> String {
    if let Some(start) = relation_end_of(k) {
        let to = k.to.as_ref().map(|to| to.table.clone()).unwrap_or_default();
        return format!("{} {to}", if start { "from" } else { "to" });
    }
    let kind = match k.kind {
        KeyKind::Primary => "primary",
        KeyKind::Unique => "unique",
        KeyKind::Index => "index",
        KeyKind::Foreign => "foreign",
        KeyKind::Check => "check",
    };
    let mut out = format!("{kind}({})", k.columns.join(", "));
    if !k.method.is_empty() {
        out += &format!(" using {}", k.method);
    }
    if !k.name.is_empty() {
        out += &format!(" {}", k.name);
    }
    if !k.options.is_empty() {
        out += &format!(" with {}", k.options);
    }
    out
}

#[test]
fn queries_of_neo4j_and_memgraph_are_cypher() {
    for text in [
        "MATCH (u:User) RETURN u",
        "match (u) where u.name = $name return u",
        "OPTIONAL MATCH (u:User)-[:FOLLOWS]->(f) RETURN f",
        "MATCH p = (a)-[*]->(b) RETURN p",
        "MATCH SHORTEST 1 (a:User)-->+(b:User) RETURN a",
        "MERGE (u:User {id: $id})",
        "CREATE (m:Movie {title: 'Up'})",
        "CREATE (:Movie)",
        "CREATE CONSTRAINT user_id FOR (u:User) REQUIRE u.id IS UNIQUE",
        "CREATE INDEX FOR (u:User) ON (u.email)",
        "CREATE RANGE INDEX user_email IF NOT EXISTS FOR (u:User) ON (u.email)",
        "CREATE INDEX ON :User(email)",
        "DROP CONSTRAINT user_id",
        "DROP INDEX ON :User(email)",
        "UNWIND $rows AS row MERGE (u:User {id: row.id})",
        "UNWIND [1, 2, 3] AS x RETURN x",
        "UNWIND range(1, 10) AS i CREATE (:Item {n: i})",
        "LOAD CSV WITH HEADERS FROM 'file:///users.csv' AS row CREATE (:User {name: row.name})",
        "FOREACH (x IN $list | CREATE (:Item {n: x}))",
        "CALL { MATCH (n) RETURN n } RETURN n",
        "CALL db.labels()",
        "CALL apoc.periodic.iterate('MATCH (n) RETURN n', 'DELETE n', {})",
        "CALL gds.graph.project('g', 'User', 'FOLLOWS')",
        "RETURN 1",
        "RETURN count(*) AS n",
        "RETURN n.name AS name",
        "DETACH DELETE n",
        "SHOW INDEXES",
        "SHOW CONSTRAINTS",
        "SHOW VECTOR INDEXES",
        "SHOW PROCEDURES YIELD name",
        "WITH $id AS id MATCH (u:User {id: id}) RETURN u",
        "WITH 1 AS x MATCH (n:Item) RETURN n",
        "EXPLAIN MATCH (n) RETURN n",
        "PROFILE MATCH (n:User) RETURN n",
        "CYPHER 5 MATCH (n) RETURN n",
        "USE movies MATCH (n:Movie) RETURN n",
        "  // the users\n  MATCH (u:User) RETURN u",
        "/* first */ MATCH (u:User) RETURN u",
        ":begin\nMATCH (u:User) RETURN u;\n:commit",
    ] {
        assert!(is_cypher(text), "{text}");
    }
}

#[test]
fn statements_of_kuzu_and_ladybug_are_cypher() {
    for text in [
        "CREATE NODE TABLE User(name STRING, age INT64, PRIMARY KEY (name))",
        "CREATE NODE TABLE IF NOT EXISTS User(name STRING PRIMARY KEY)",
        "CREATE REL TABLE Follows(FROM User TO User, since DATE)",
        "CREATE REL TABLE GROUP Knows(FROM User TO User, FROM User TO City)",
        "COPY User FROM \"user.csv\"",
        "COPY User FROM 'user.csv' (HEADER = true)",
        "COPY User FROM [\"a.csv\", \"b.csv\"]",
        "COPY User FROM (MATCH (u:Person) RETURN u.name)",
    ] {
        assert!(is_cypher(text), "{text}");
    }
}

#[test]
fn sql_and_sentences_are_no_cypher() {
    for text in [
        "",
        "SELECT * FROM users",
        "INSERT INTO users (name) VALUES ($1)",
        "UPDATE users SET name = $1",
        "DELETE FROM users WHERE id = $1",
        "CREATE TABLE users (id int)",
        "CREATE INDEX users_email ON users (email)",
        "CREATE UNIQUE INDEX users_email ON users (email)",
        "CREATE INDEX ON users (email)",
        "DROP INDEX users_email",
        "DROP TABLE users",
        "MERGE INTO users USING staged ON users.id = staged.id",
        "WITH recent AS (SELECT * FROM orders) SELECT * FROM recent",
        "WITH x AS (VALUES (1)) SELECT * FROM x",
        "COPY users FROM STDIN",
        "COPY users FROM '/data/users.csv' WITH (FORMAT csv)",
        "COPY users (id, name) FROM STDIN",
        "COPY users FROM PROGRAM 'cat x'",
        "CALL refresh_stats()",
        "CALL public.refresh_stats()",
        "SHOW TABLES",
        "SHOW INDEX FROM users",
        "SHOW DATABASES",
        "Match the users by their names",
        "Match (optional) items with the list",
        "Create a new user",
        "Create (and keep) a list",
        "Merge the two lists",
        "Return the value",
        "Return value.",
        "Return it as soon as you can",
        "Return, then stop",
        "Unwind the stack as needed",
        "Load csv files into the table",
        "Copy files from backup",
        "Copy the files from \"here\"",
        "Show constraints in the panel",
        "With the users we can do more",
        "Use the force",
        "Drop the table",
        "users",
        ":User",
    ] {
        assert!(!is_cypher(text), "{text}");
    }
}

#[test]
fn a_match_reads_and_a_create_writes() {
    assert_eq!(uses("MATCH (u:User) RETURN u"), [":User"]);
    assert_eq!(uses("CREATE (u:User {name: $name})"), [":User!"]);
    assert_eq!(uses("MERGE (u:User {id: $id})"), [":User!"]);
    assert_eq!(
        uses("MATCH (a:User), (b:User) CREATE (a)-[:FOLLOWS]->(b)"),
        [":User", "[:FOLLOWS]!"]
    );
    assert_eq!(
        uses("MATCH (u:User)-[r:WROTE]->(p:Post) RETURN u, p"),
        [":User", "[:WROTE]", ":Post"]
    );
    assert_eq!(
        uses("MATCH (u:User)<-[:FOLLOWS]-(f:User) RETURN f"),
        [":User", "[:FOLLOWS]"]
    );
    // A pattern of `MERGE` writes all labels and types written in it.
    assert_eq!(
        uses("MATCH (u:User) MERGE (u)-[:LIKES]->(m:Movie {title: $title})"),
        [":User", "[:LIKES]!", ":Movie!"]
    );
}

#[test]
fn several_labels_and_types_are_each_used() {
    assert_eq!(uses("MATCH (n:User:Admin) RETURN n"), [":User", ":Admin"]);
    assert_eq!(uses("MATCH (n:User|Admin) RETURN n"), [":User", ":Admin"]);
    assert_eq!(uses("MATCH (n:User&!Admin) RETURN n"), [":User", ":Admin"]);
    assert_eq!(uses("MATCH (n IS User) RETURN n"), [":User"]);
    assert_eq!(uses("MATCH ()-[r:LIKES|LOVES]->() RETURN r"), ["[:LIKES]", "[:LOVES]"]);
    assert_eq!(uses("MATCH ()-[r:LIKES|:LOVES]->() RETURN r"), ["[:LIKES]", "[:LOVES]"]);
    assert_eq!(uses("MATCH (n:`Movie Star`) RETURN n"), [":Movie Star"]);
    assert_eq!(uses("MATCH (a)-[:KNOWS*1..3]->(b) RETURN b"), ["[:KNOWS]"]);
}

#[test]
fn a_label_in_a_condition_is_read() {
    assert_eq!(uses("MATCH (n) WHERE n:Admin RETURN n"), [":Admin"]);
    assert_eq!(uses("MATCH ()-[r]->() WHERE r:LIKES RETURN r"), ["[:LIKES]"]);
    assert_eq!(
        uses("MATCH (u:User) WHERE EXISTS { (u)-[:OWNS]->(:Car) } RETURN u"),
        [":User", "[:OWNS]", ":Car"]
    );
    assert_eq!(
        uses("MATCH (u:User) RETURN COUNT { (u)-[:FOLLOWS]->() } AS n"),
        [":User", "[:FOLLOWS]"]
    );
    assert_eq!(
        uses("MATCH (u:User) RETURN [(u)-[:WROTE]->(p:Post) | p.title] AS titles"),
        [":User", "[:WROTE]", ":Post"]
    );
    assert_eq!(uses("MATCH (n) RETURN {admin: n:Admin} AS m"), [":Admin"]);
}

/// A label that `WHERE` asks of a variable is one it can have, so a `DELETE` or
/// `SET` of the variable writes it; not behind `NOT`, and not in a list.
#[test]
fn a_label_that_where_asks_of_a_variable_is_written_with_it() {
    assert_eq!(
        uses("MATCH (n {uuid: $uuid}) WHERE n:Entity OR n:Episodic OR n:Community DETACH DELETE n"),
        [":Entity!", ":Episodic!", ":Community!"]
    );
    assert_eq!(
        uses(
            "MATCH (n {uuid: $uuid}) WHERE n:Entity OR n:Community \
             OPTIONAL MATCH (n)-[r]-() WITH collect(r.uuid) AS edge_uuids, n \
             DETACH DELETE n RETURN edge_uuids"
        ),
        [":Entity!", ":Community!"]
    );
    assert_eq!(uses("MATCH (n) WHERE n:Draft SET n.seen = true"), [":Draft!"]);
    assert_eq!(uses("MATCH (n) WHERE n:Draft RETURN n"), [":Draft"]);
    assert_eq!(uses("MATCH (n) WHERE NOT n:Admin DETACH DELETE n"), [":Admin"]);
    assert_eq!(uses("MATCH (n) WHERE n.old AND NOT n:Admin DELETE n"), [":Admin"]);
    assert_eq!(uses("MATCH (n) WHERE n:!Admin DELETE n"), [":Admin"]);
    assert_eq!(
        uses("MATCH (n:User) WHERE any(x IN n.tags WHERE x:Tag) DELETE n"),
        [":User!", ":Tag"]
    );
}

#[test]
fn set_remove_and_delete_write_the_labels_of_their_variable() {
    assert_eq!(uses("MATCH (u:User {id: $id}) SET u.name = $name"), [":User!"]);
    assert_eq!(uses("MATCH (u:User) SET u:Admin"), [":User!", ":Admin!"]);
    assert_eq!(uses("MATCH (u:User) REMOVE u:Admin"), [":User!", ":Admin!"]);
    assert_eq!(uses("MATCH (u:User) REMOVE u.age"), [":User!"]);
    assert_eq!(uses("MATCH (u:User) DETACH DELETE u"), [":User!"]);
    assert_eq!(
        uses("MATCH (u:User)-[r:FOLLOWS]->(f:User) DELETE r"),
        [":User", "[:FOLLOWS]!"]
    );
    assert_eq!(
        uses("MATCH (u:User), (p:Post) SET u.seen = true, p += $changes"),
        [":User!", ":Post!"]
    );
    // A variable that no pattern gives a label writes nothing known.
    assert_eq!(
        uses("MATCH (n) WHERE n.id = $id SET n.name = $name"),
        Vec::<String>::new()
    );
    assert_eq!(
        uses("MERGE (u:User {id: $id}) ON CREATE SET u.created = timestamp() ON MATCH SET u.seen = 1"),
        [":User!"]
    );
}

#[test]
fn a_variable_keeps_its_labels_where_it_is_passed_on() {
    assert_eq!(
        uses("MATCH (u:User) WITH u CALL { WITH u SET u.n = 1 } RETURN u"),
        [":User!"]
    );
    assert_eq!(uses("MATCH (u:User) CALL (u) { SET u.n = 1 } RETURN u"), [":User!"]);
    assert_eq!(uses("MATCH (u:User) CALL (*) { SET u.n = 1 } RETURN u"), [":User!"]);
    // What a subquery returns is seen behind it.
    assert_eq!(uses("CALL { MATCH (p:Post) RETURN p } SET p.seen = true"), [":Post!"]);
    assert_eq!(
        uses("CALL { MATCH (a:Post) RETURN a UNION MATCH (a:Note) RETURN a } SET a.seen = true"),
        [":Post!", ":Note!"]
    );
    assert_eq!(uses("MATCH (u:User) WITH * SET u.n = 1"), [":User!"]);
    assert_eq!(uses("MATCH (u:User) WITH u AS v SET v.n = 1"), [":User!"]);
    assert_eq!(
        uses("MATCH (u:User) WITH DISTINCT u WHERE u.n > 1 SET u.n = 0"),
        [":User!"]
    );
}

#[test]
fn a_variable_has_no_labels_where_it_is_not_passed_on() {
    // `WITH` passes on only what it names.
    assert_eq!(
        uses("MATCH (n:User) WITH count(n) AS users MATCH (n:Post) DETACH DELETE n RETURN users"),
        [":User", ":Post!"]
    );
    assert_eq!(
        uses("MATCH (a:Account) WITH a.id AS id MATCH (a:Audit {account: id}) SET a.checked = true"),
        [":Account", ":Audit!"]
    );
    // Each part of a `UNION` starts anew.
    assert_eq!(
        uses("MATCH (u:User) RETURN u UNION MATCH (u:Admin) SET u.x = 1 RETURN u"),
        [":User", ":Admin!"]
    );
    assert_eq!(
        uses("MATCH (u:User) RETURN u.name AS name UNION MATCH (u:Admin) SET u.seen = true RETURN u.name AS name"),
        [":User", ":Admin!"]
    );
    // A subquery sees only what it imports.
    assert_eq!(
        uses("MATCH (n:User) CALL { MATCH (n:Post) DELETE n } RETURN count(*)"),
        [":User", ":Post!"]
    );
    assert_eq!(
        uses("MATCH (n:User), (m:Group) CALL (m) { DETACH DELETE n } RETURN m"),
        [":User", ":Group"]
    );
    // What a list, `EXISTS { }` or `FOREACH` binds stays inside.
    assert_eq!(
        uses("MATCH (p:Post) WITH p, [(p)-[:TAGGED]->(t:Tag) | t.name] AS tags MATCH (t:Draft) DETACH DELETE t"),
        [":Post", "[:TAGGED]", ":Tag", ":Draft!"]
    );
    assert_eq!(
        uses("MATCH (n:User) WHERE EXISTS { MATCH (n)-[:SENT]->(m:Spam) } WITH n MATCH (n)-[:GOT]->(m:Ham) DELETE m"),
        [":User", "[:SENT]", ":Spam", "[:GOT]", ":Ham!"]
    );
    assert_eq!(
        uses("MATCH (u:User) FOREACH (x IN [1] | MERGE (t:Tag {n: x})) WITH u MATCH (t:Old) DELETE t"),
        [":User", ":Tag!", ":Old!"]
    );
    // A label in a condition says nothing of what is changed.
    assert_eq!(
        uses("MATCH (n:User) WHERE NOT (n:Admin) SET n.flag = true"),
        [":User!", ":Admin"]
    );
    assert_eq!(
        uses("MATCH (n:User) WHERE (n:Admin) OR n.age > 3 SET n.flag = true"),
        [":User!", ":Admin"]
    );
}

#[test]
fn maps_parameters_strings_and_functions_give_no_labels() {
    assert_eq!(
        uses("MATCH (u:User {name: 'Ann:Admin', role: $role}) RETURN u"),
        [":User"]
    );
    assert_eq!(
        uses("MATCH (u:User) RETURN u {.name, .age, total: count(*)}"),
        [":User"]
    );
    assert_eq!(uses("MATCH (u:User) // :Admin\nRETURN u /* (x:Hidden) */"), [":User"]);
    assert_eq!(uses("MATCH (u:User) WHERE u.kind = ':Admin' RETURN u"), [":User"]);
    assert_eq!(
        uses("CALL apoc.create.node(['Person'], {name: $name}) YIELD node RETURN node"),
        Vec::<String>::new()
    );
    assert_eq!(
        uses("MATCH (u:User) RETURN CASE WHEN u.age > 18 THEN 'adult' ELSE 'child' END AS kind"),
        [":User"]
    );
    assert_eq!(
        uses("MATCH (u:User) RETURN [x IN u.tags WHERE x <> '' | toUpper(x)] AS tags"),
        [":User"]
    );
    assert_eq!(
        uses("MATCH (n {created: datetime({year: 2024})}) RETURN n"),
        Vec::<String>::new()
    );
}

#[test]
fn labels_that_the_program_puts_in_are_skipped() {
    assert_eq!(uses("MATCH (n:$($label)) RETURN n"), Vec::<String>::new());
    assert_eq!(uses("MATCH (n:{label}) RETURN n"), Vec::<String>::new());
    assert_eq!(uses("MATCH (n:%s) RETURN n"), Vec::<String>::new());
    assert_eq!(uses("MATCH (n:User_{kind}) RETURN n"), Vec::<String>::new());
    assert_eq!(uses("MATCH (n:User${kind}) RETURN n"), Vec::<String>::new());
    assert_eq!(uses("MATCH (n:{prefix}User) RETURN n"), Vec::<String>::new());
    assert_eq!(uses("MATCH (n:${label}) RETURN n"), Vec::<String>::new());
    assert_eq!(uses("MATCH ()-[r:{kind}]->() RETURN r"), Vec::<String>::new());
    // A map behind a label is no hole.
    assert_eq!(uses("MATCH (n:User{id: 1}) RETURN n"), [":User"]);
}

#[test]
fn each_name_is_given_once_in_the_order_it_first_appears() {
    assert_eq!(
        uses("MATCH (a:User) MATCH (b:Post) CREATE (c:User) RETURN a, b"),
        [":User!", ":Post"]
    );
    assert_eq!(uses("MATCH (u:User) RETURN u; CREATE (p:Post)"), [":User", ":Post!"]);
}

#[test]
fn statements_about_the_schema_are_no_uses() {
    assert_eq!(
        uses("CREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE"),
        Vec::<String>::new()
    );
    assert_eq!(
        uses("CREATE NODE TABLE User(name STRING PRIMARY KEY)"),
        Vec::<String>::new()
    );
    assert_eq!(uses("SELECT * FROM users"), Vec::<String>::new());
    assert_eq!(uses("Match the users"), Vec::<String>::new());
}

#[test]
fn foreach_and_load_csv_write_what_they_create() {
    assert_eq!(uses("FOREACH (x IN $tags | MERGE (:Tag {name: x}))"), [":Tag!"]);
    assert_eq!(
        uses("LOAD CSV WITH HEADERS FROM 'file:///m.csv' AS row MERGE (m:Movie {id: row.id})"),
        [":Movie!"]
    );
    assert_eq!(
        uses("UNWIND $rows AS row MATCH (a:User {id: row.a}) MERGE (a)-[:FOLLOWS]->(:User {id: row.b})"),
        [":User!", "[:FOLLOWS]!"]
    );
}

#[test]
fn copy_of_kuzu_writes_its_table() {
    assert_eq!(
        uses("CREATE NODE TABLE User(name STRING PRIMARY KEY); COPY User FROM \"user.csv\""),
        [":User!"]
    );
    assert_eq!(
        uses("CREATE REL TABLE Follows(FROM User TO User); COPY Follows FROM \"follows.csv\""),
        ["[:Follows]!"]
    );
    // Kuzu does not tell names apart by case: the table is as it was made.
    assert_eq!(
        uses("CREATE REL TABLE Follows(FROM User TO User);\nCOPY follows FROM \"f.csv\""),
        ["[:Follows]!"]
    );
    // Without the table it is not known whether it holds nodes or
    // relationships.
    assert_eq!(uses("COPY Follows FROM \"follows.csv\""), Vec::<String>::new());
    assert_eq!(uses("COPY users FROM STDIN"), Vec::<String>::new());
}

#[test]
fn constraints_of_neo4j_five() {
    assert_eq!(
        schema("CREATE CONSTRAINT user_id IF NOT EXISTS FOR (u:User) REQUIRE u.id IS UNIQUE"),
        ["0: :User (id, unique(id) user_id)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT FOR (u:User) REQUIRE (u.first, u.last) IS NODE KEY"),
        ["0: :User (first not null, last not null, primary(first, last))"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT FOR (u:User) REQUIRE u.name IS NOT NULL"),
        ["0: :User (name not null)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT FOR (u:User) REQUIRE u.age IS :: INTEGER"),
        ["0: :User (age INTEGER)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT FOR (u:User) REQUIRE u.tags IS TYPED LIST<STRING NOT NULL>"),
        ["0: :User (tags LIST<STRING NOT NULL>)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT FOR ()-[f:FOLLOWS]-() REQUIRE f.since IS NOT NULL"),
        ["0: [:FOLLOWS] (since not null)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT FOR ()-[o:OWNS]-() REQUIRE o.id IS REL KEY"),
        ["0: [:OWNS] (id not null, primary(id))"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT FOR (u:User) REQUIRE u.email IS UNIQUE OPTIONS {indexProvider: 'range-1.0'}"),
        ["0: :User (email, unique(email) with indexProvider = range-1.0)"]
    );
}

#[test]
fn constraints_of_neo4j_three_and_four() {
    assert_eq!(
        schema("CREATE CONSTRAINT ON (u:User) ASSERT u.id IS UNIQUE"),
        ["0: :User (id, unique(id))"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT user_name ON (u:User) ASSERT exists(u.name)"),
        ["0: :User (name not null)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT ON (u:User) ASSERT (u.a, u.b) IS NODE KEY"),
        ["0: :User (a not null, b not null, primary(a, b))"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT nonsense FOR (u:User) REQUIRE u.id IS SOMETHING"),
        ["0: unread :User: a constraint that is not understood"]
    );
}

#[test]
fn indexes_of_neo4j() {
    assert_eq!(
        schema("CREATE INDEX user_email FOR (u:User) ON (u.email)"),
        ["0: :User (email, index(email) user_email)"]
    );
    assert_eq!(
        schema("CREATE RANGE INDEX IF NOT EXISTS FOR (u:User) ON (u.a, u.b)"),
        ["0: :User (a, b, index(a, b) using range)"]
    );
    assert_eq!(
        schema("CREATE TEXT INDEX bios FOR (u:User) ON (u.bio)"),
        ["0: :User (bio, index(bio) using text bios)"]
    );
    assert_eq!(
        schema("CREATE POINT INDEX FOR (p:Place) ON (p.location)"),
        ["0: :Place (location, index(location) using point)"]
    );
    assert_eq!(
        schema("CREATE INDEX FOR ()-[r:RATED]-() ON (r.stars)"),
        ["0: [:RATED] (stars, index(stars))"]
    );
    assert_eq!(
        schema("CREATE INDEX ON :User(email)"),
        ["0: :User (email, index(email))"]
    );
    // A lookup index is of all labels.
    assert_eq!(
        schema("CREATE LOOKUP INDEX FOR (n) ON EACH labels(n)"),
        Vec::<String>::new()
    );
}

#[test]
fn indexes_and_constraints_of_memgraph() {
    assert_eq!(
        schema("CREATE INDEX ON :Person(name, age);"),
        ["0: :Person (name, age, index(name, age))"]
    );
    // An index of a label alone says nothing about its properties.
    assert_eq!(schema("CREATE INDEX ON :Person;"), Vec::<String>::new());
    assert_eq!(
        schema("CREATE EDGE INDEX ON :RATED(stars);"),
        ["0: [:RATED] (stars, index(stars))"]
    );
    assert_eq!(
        schema("CREATE VECTOR INDEX docs ON :Doc(embedding) WITH CONFIG {\"dimension\": 256, \"metric\": \"cos\"};"),
        ["0: :Doc (embedding, index(embedding) using vector docs with dimension = 256, metric = cos)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT ON (n:Person) ASSERT EXISTS (n.email);"),
        ["0: :Person (email not null)"]
    );
    assert_eq!(
        schema("CREATE CONSTRAINT ON (n:Person) ASSERT n.email, n.name IS UNIQUE;"),
        ["0: :Person (email, name, unique(email, name))"]
    );
}

#[test]
fn a_fulltext_index_is_a_key_of_each_label() {
    assert_eq!(
        schema("CREATE FULLTEXT INDEX titles FOR (n:Movie|Book) ON EACH [n.title, n.summary]"),
        [
            "0: :Movie (title, summary, index(title, summary) using fulltext titles)",
            "0: :Book (title, summary, index(title, summary) using fulltext titles)",
        ]
    );
}

#[test]
fn a_vector_index_keeps_its_settings() {
    let text = "CREATE VECTOR INDEX moviePlots IF NOT EXISTS\nFOR (m:Movie) ON m.embedding\nOPTIONS {indexConfig: {\n  `vector.dimensions`: 1536,\n  `vector.similarity_function`: 'cosine'\n}}";
    assert_eq!(
        schema(text),
        ["0: :Movie (embedding, index(embedding) using vector moviePlots with dimensions = 1536, similarity = cosine)"]
    );
}

#[test]
fn dropped_constraints_and_indexes_are_dropped_keys() {
    assert_eq!(schema("DROP CONSTRAINT user_id"), ["0:  drop key user_id"]);
    assert_eq!(schema("DROP CONSTRAINT user_id IF EXISTS"), ["0:  drop key user_id"]);
    assert_eq!(schema("DROP INDEX user_email"), ["0:  drop key user_email"]);
    assert_eq!(schema("DROP INDEX ON :User(email)"), ["0: :User drop key "]);
    assert_eq!(
        schema("DROP CONSTRAINT ON (u:User) ASSERT u.id IS UNIQUE"),
        ["0: :User drop key "]
    );
}

/// A drop of a label that the program puts in, as code that drops every index
/// it finds does (`f"DROP INDEX ON :{label}({field})"`), says nothing about the
/// schema; nor do index and constraint statements for such a label.
#[test]
fn a_drop_of_a_label_the_program_puts_in_says_nothing() {
    for text in [
        "DROP INDEX ON :{hole}({hole})",
        "DROP INDEX ON :{}(name)",
        "DROP INDEX ON :User{hole}(name)",
        "DROP INDEX ON :%s(name)",
        "DROP INDEX ON :$label(name)",
        "DROP CONSTRAINT ON (n:{hole}) ASSERT n.id IS UNIQUE",
        "DROP CONSTRAINT ON (n) ASSERT n.id IS UNIQUE",
        "CREATE INDEX ON :{hole}(name)",
        "CREATE INDEX FOR (n:{hole}) ON (n.name)",
        "CREATE CONSTRAINT FOR (n:{hole}) REQUIRE n.id IS UNIQUE",
        "DROP INDEX FOR (n:{hole}) ON (n.name)",
        "DROP FULLTEXT INDEX FOR (n:{hole}) ON (n.name)",
    ] {
        assert_eq!(schema(text), Vec::<String>::new(), "{text}");
    }
}

/// A key whose name the program puts in is a key without a known name; what
/// it is for is still read.
#[test]
fn a_key_whose_name_the_program_puts_in_is_still_read() {
    for text in [
        "CREATE CONSTRAINT {hole} IF NOT EXISTS FOR (n:User) REQUIRE n.id IS UNIQUE",
        "CREATE CONSTRAINT user_{hole} FOR (n:User) REQUIRE n.id IS UNIQUE",
        "CREATE INDEX {hole} IF NOT EXISTS FOR (n:User) ON (n.name)",
        "CREATE INDEX idx_{hole}_name FOR (n:User) ON (n.name)",
    ] {
        let said = schema(text);
        assert_eq!(said.len(), 1, "{text}: {said:?}");
        assert!(
            said[0].starts_with("0: :User (") && !said[0].contains("unread"),
            "{text}: {said:?}"
        );
    }
}

#[test]
fn data_says_which_labels_types_and_properties_there_are() {
    assert_eq!(
        schema("CREATE (u:User {name: 'Ann', age: 31, score: 1.5, admin: true, tags: ['a'], born: date()})"),
        ["0: :User (name STRING, age INTEGER, score FLOAT, admin BOOLEAN, tags LIST, born)"]
    );
    assert_eq!(
        schema("CREATE (a:User {id: 1})-[:FOLLOWS {since: 2020}]->(b:User {id: 2})"),
        [
            "0: :User (id INTEGER)",
            "0: [:FOLLOWS] (since INTEGER, from :User, to :User)"
        ]
    );
    assert_eq!(
        schema("MATCH (a:User), (m:Movie) CREATE (m)<-[:RATED {stars: -1}]-(a)"),
        ["0: [:RATED] (stars INTEGER, from :User, to :Movie)"]
    );
    // Without a direction neither end is known.
    assert_eq!(
        schema("MERGE (a:User)-[:KNOWS]-(b:User)"),
        ["0: :User ()", "0: [:KNOWS] ()"]
    );
    assert_eq!(
        schema("MATCH (u:User {id: 1}) SET u.nick = 'x', u.rank = $rank"),
        ["0: :User (nick STRING, rank)"]
    );
    // A query that only reads says nothing.
    assert_eq!(schema("MATCH (u:User) RETURN u.name"), Vec::<String>::new());
}

#[test]
fn what_a_script_said_already_is_not_said_again() {
    let text = "CREATE (:User {name: 'Ann'});\nCREATE (:User {name: 'Bob'});\nCREATE (:User {name: 'Cy', age: 3});";
    assert_eq!(schema(text), ["0: :User (name STRING)", "2: :User (age INTEGER)"]);
}

#[test]
fn statements_are_cut_at_semicolons_outside_of_strings_and_comments() {
    let text = "// users; and more\nCREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE;\n\nCREATE (:Note {text: 'a; b'});\n/* ; */ CREATE INDEX FOR (n:Note) ON (n.text)";
    assert_eq!(
        schema(text),
        [
            "1: :User (id, unique(id))",
            "3: :Note (text STRING)",
            "4: :Note (text, index(text))",
        ]
    );
}

#[test]
fn commands_of_cypher_shell_are_skipped() {
    let text = ":param id => 1\n:begin\nCREATE (:User {id: 1});\n:commit";
    assert_eq!(schema(text), ["2: :User (id INTEGER)"]);
}

#[test]
fn node_and_rel_tables_of_kuzu() {
    let text = "CREATE NODE TABLE User(name STRING, age INT64 DEFAULT 0, tags STRING[], PRIMARY KEY (name));\n\
                CREATE NODE TABLE IF NOT EXISTS City(id SERIAL PRIMARY KEY, name STRING);\n\
                CREATE REL TABLE Follows(FROM User TO User, since DATE, MANY_ONE);\n\
                CREATE REL TABLE GROUP LivesIn(FROM User TO City, FROM City TO City);";
    assert_eq!(
        schema(text),
        [
            "0: :User (name STRING not null, age INT64 null default 0, tags STRING[] null, primary(name))",
            "1: :City if missing (id SERIAL not null, name STRING null, primary(id))",
            "2: [:Follows] (since DATE null, from :User, to :User) -- many to one",
            "3: [:LivesIn] (from :User, to :City, from :City)",
        ]
    );
}

#[test]
fn alter_and_drop_table_in_a_text_of_kuzu() {
    let text = "CREATE NODE TABLE User(name STRING PRIMARY KEY);\n\
                CREATE REL TABLE Follows(FROM User TO User);\n\
                ALTER TABLE User ADD age INT64 DEFAULT 1;\n\
                ALTER TABLE User DROP age;\n\
                ALTER TABLE User RENAME name TO handle;\n\
                ALTER TABLE Follows RENAME TO Watches;\n\
                ALTER TABLE Unknown ADD x INT64;\n\
                DROP TABLE Follows;";
    let all = schema(text);
    assert_eq!(
        all[2..],
        [
            "2: :User add age INT64 null default 1",
            "3: :User drop age",
            "4: :User rename name to handle",
            "5: rename [:Follows] to [:Watches]",
            "6: unread : changes the table Unknown, and nothing here says whether it holds nodes or relationships",
            "7: drop [:Follows]",
        ]
    );
    // Without a statement of Kuzu, `ALTER TABLE` and `DROP TABLE` are SQL.
    assert_eq!(
        schema("ALTER TABLE users ADD age INT;\nDROP TABLE users;"),
        Vec::<String>::new()
    );
}

#[test]
fn queries_of_every_day_are_cypher() {
    for text in [
        "MATCH p = shortestPath((a:User {id: $a})-[:KNOWS*..6]-(b:User {id: $b})) RETURN p",
        "MATCH p=allShortestPaths((a:User)-[*]-(b:User)) RETURN p",
        "MATCH (a:Station {name: $from}) ((x)-[:LINK]->(y)){1,5} (b:Station) RETURN b",
        "MATCH (a:Station)((x)-[:LINK]->(y))+(b:Station) RETURN b",
        "MATCH ((a:Station)-[:LINK]->(b:Station)){2,3} RETURN a",
        "USING PERIODIC COMMIT 500\nLOAD CSV WITH HEADERS FROM 'file:///u.csv' AS row\nMERGE (u:User {id: row.id})",
        ":auto LOAD CSV WITH HEADERS FROM 'file:///u.csv' AS row CALL { WITH row MERGE (u:User {id: row.id}) } IN TRANSACTIONS OF 1000 ROWS",
        "CALL { MATCH (n:Old) DETACH DELETE n } IN TRANSACTIONS OF 10000 ROWS",
        "OPTIONAL MATCH (u:User {id: $id})\nOPTIONAL MATCH (u)-[:OWNS]->(c:Car)\nRETURN u, collect(c)",
        "MERGE (u:User {email: $email}) ON CREATE SET u.created = timestamp() ON MATCH SET u.seen = timestamp() RETURN u",
        "CREATE (n $props) RETURN n",
        "match (u:User)\n  where u.age > 30\n  return u.name",
        "MATCH (`my user`:`App User`)-[:`LIVES IN`]->(c:City) RETURN c",
        "USE shop.products MATCH (p:Product) RETURN p",
        "CYPHER runtime=slotted planner=cost MATCH (n:User) RETURN n",
        "CALL db.index.vector.queryNodes('docs', 10, $embedding) YIELD node, score RETURN node.text, score",
        "RETURN {name: 'x'} AS m",
        "RETURN apoc.version() AS version",
        "WITH $rows AS rows UNWIND rows AS row MERGE (u:User {id: row.id})",
        "UNWIND [{id: 1}, {id: 2}] AS row CREATE (:Item {id: row.id})",
        "CREATE INDEX ON :Person(name);",
        "CREATE EDGE INDEX ON :RATED(stars)",
        "CREATE FULLTEXT INDEX titles IF NOT EXISTS FOR (n:Movie|Book) ON EACH [n.title]",
        "FOREACH (n IN nodes($p) | SET n.marked = true)",
        "// count; then list\nMATCH (n:User) RETURN count(n)",
        ":param limit => 10\n:param name => 'x'\nMATCH (n:User) RETURN n LIMIT $limit",
        "MERGE (a)-[:KNOWS]->(b)",
        "CREATE CONSTRAINT `user id` IF NOT EXISTS FOR (u:User) REQUIRE u.id IS UNIQUE",
        "WITH {id: 1} AS m MERGE (u:User {id: m.id})",
        "MATCH (u:User) WHERE EXISTS { (u)-[:OWNS]->(:Car) } RETURN u",
        "MATCH (order:Order)-[:CONTAINS]->(p:Product) RETURN order, p",
        "MATCH (n) RETURN n",
        "INSERT (u:User {name: 'Ann'})",
        "\u{feff}MATCH (u:User) RETURN u",
        // Kuzu and LadybugDB
        "LOAD FROM \"user.csv\" (header = true) MERGE (:User {name: name})",
        "COPY (MATCH (u:User) RETURN u.*) TO \"users.csv\"",
        "CREATE REL TABLE GROUP IF NOT EXISTS Knows(FROM User TO User, FROM User TO City)",
        "CALL show_tables() RETURN *",
    ] {
        assert!(is_cypher(text), "{text}");
    }
}

#[test]
fn more_sql_sentences_and_format_strings_are_no_cypher() {
    for text in [
        "WITH moved AS (DELETE FROM queue RETURNING *) INSERT INTO done SELECT * FROM moved",
        "WITH t AS MATERIALIZED (SELECT 1) SELECT * FROM t",
        "WITH ids(id) AS (VALUES (:first), (:second)) DELETE FROM items USING ids WHERE items.id = ids.id",
        "WITH x AS NOT MATERIALIZED (VALUES (:a)) DELETE FROM t USING x WHERE t.id = x.column1",
        "MERGE INTO users u USING (SELECT :id AS id FROM dual) s ON (u.id = s.id) WHEN MATCHED THEN UPDATE SET u.name = :name",
        "MERGE dbo.Users AS t USING src AS s ON t.id = s.id WHEN MATCHED THEN UPDATE SET t.name = s.name;",
        "CREATE INDEX ON items USING hnsw (embedding vector_cosine_ops) WITH (m = 16)",
        "CREATE FULLTEXT INDEX ft_body ON articles (title, body)",
        "CREATE VECTOR INDEX docs_hnsw ON docs (embedding) ORGANIZATION INMEMORY NEIGHBOR GRAPH",
        "SELECT * FROM t WHERE a = 'MATCH (x)'",
        "SELECT * FROM cypher('g', $$ MATCH (v:Person) RETURN v $$) AS (v agtype)",
        "COPY users FROM '/tmp/u.csv' (FORMAT csv, HEADER true)",
        "COPY (SELECT * FROM users) TO STDOUT",
        "DROP INDEX IF EXISTS users_email",
        "CALL app.cleanup(:days)",
        "CALL graph.rebuild_edges()",
        "INSERT INTO users (name) VALUES (:name)",
        "SHOW PRIVILEGES",
        "RETURN NEW;",
        "Match the users and create a list",
        "Match (users) where possible",
        "Merge (dedupe) with the existing records",
        "Create (or replace) the view",
        "Return 404 if the user is missing",
        "Return $5 to the customer",
        "Return distinct values",
        "Load CSV from the bucket into the warehouse",
        "Load from the cache",
        "Call {method} failed with {status}",
        "Show indexes for the table",
        "Insert (a row) into the table",
    ] {
        assert!(!is_cypher(text), "{text}");
    }
}

#[test]
fn nothing_panics_on_odd_text() {
    for text in [
        "",
        ";",
        ";;;",
        "MATCH",
        "MATCH (",
        "MATCH (n:",
        "MATCH (n:`",
        "MATCH (n:`a``",
        "MATCH (n {",
        "MATCH ()-[",
        "MATCH ()-[:",
        "MATCH (n) SET n.",
        "MATCH (n) SET n.x =",
        "MATCH (n:(",
        "MATCH (n:(A|",
        "MATCH (n) WITH",
        "MATCH (n) WITH n AS",
        "MATCH (n) RETURN",
        "MATCH (n) UNWIND",
        "MATCH (n) UNWIND x AS",
        "MATCH (n) CALL (",
        "MATCH (n) CALL (n) {",
        "MATCH (n) CALL { WITH",
        "CALL { RETURN 1 }}}",
        "RETURN [x IN",
        "RETURN all(r IN",
        "RETURN reduce(",
        "RETURN reduce(a = 0,",
        "MATCH (a) YIELD",
        "LOAD CSV WITH HEADERS",
        "CREATE (a)-[:R]->",
        "CREATE (a)-[:R {x: 'unclosed",
        "CREATE (a {x: \"\\",
        "CREATE (a {x: '\\é",
        "RETURN 1e",
        "RETURN 0x",
        "RETURN $",
        "RETURN $`",
        "UNWIND [",
        "UNWIND $x AS",
        "CALL {",
        "CALL (",
        "CALL a.",
        "COPY",
        "COPY (",
        "COPY X FROM",
        "COPY X FROM (",
        "COPY X FROM [",
        "CREATE NODE TABLE",
        "CREATE NODE TABLE T",
        "CREATE NODE TABLE T(",
        "CREATE NODE TABLE T()",
        "CREATE NODE TABLE T(,)",
        "CREATE NODE TABLE T(PRIMARY KEY)",
        "CREATE NODE TABLE T(PRIMARY KEY ())",
        "CREATE NODE TABLE T(PRIMARY(id))",
        "CREATE NODE TABLE T(default)",
        "CREATE NODE TABLE T(x DEFAULT)",
        "CREATE NODE TABLE T(x PRIMARY)",
        "CREATE NODE TABLE T(id INT64);\nALTER TABLE T ADD",
        "CREATE NODE TABLE T(id INT64);\nALTER TABLE T ADD PRIMARY",
        "CREATE NODE TABLE T(id INT64);\nALTER TABLE T ADD IF NOT EXISTS",
        "CREATE REL TABLE R(FROM)",
        "CREATE REL TABLE R(FROM A TO)",
        "CREATE REL TABLE GROUP",
        "CREATE REL TABLE GROUP IF",
        "CREATE CONSTRAINT",
        "CREATE CONSTRAINT FOR",
        "CREATE CONSTRAINT FOR (n:L) REQUIRE",
        "CREATE CONSTRAINT FOR (n:L) REQUIRE n.p IS",
        "CREATE CONSTRAINT FOR (n:L) REQUIRE n.p IS ::",
        "CREATE CONSTRAINT IF NOT EXISTS",
        "CREATE INDEX",
        "CREATE INDEX FOR",
        "CREATE INDEX FOR (n:L) ON",
        "CREATE INDEX FOR (n:L) ON EACH",
        "CREATE INDEX ON :",
        "CREATE INDEX ON :L(",
        "CREATE VECTOR INDEX v FOR (n:L) ON n.e OPTIONS {indexConfig: {",
        "CREATE VECTOR INDEX v FOR (n:L) ON n.e OPTIONS",
        "DROP INDEX ON :",
        "DROP CONSTRAINT",
        "DROP CONSTRAINT ON",
        "DROP CONSTRAINT ON ()-[",
        "DROP INDEX",
        "EXPLAIN",
        "CYPHER runtime=",
        "USE",
        "USE db.",
        "USE g(",
        "USING PERIODIC COMMIT",
        ":begin",
        ":",
        ":auto",
        ":auto ",
        "MATCH (n:$(",
        "MATCH (n:User{",
        "MATCH (n:User{}) RETURN n",
        "MATCH (n:User) RETURN n {.",
        "FOREACH (",
        "LOAD CSV FROM",
        "LOAD FROM",
        "SHOW",
        "MATCH (a) WHERE (a:",
        "MATCH (a)-[r]->(b) DELETE",
        "MATCH (a) REMOVE a:",
        "CREATE (a:A)<-[:R]-",
        "CREATE (a:A)-[:R]-(",
        "\u{feff}",
        "\u{feff}MATCH (n:User) RETURN n",
        "MATCH (n:Ünïcödé)-[:ÄÖ]->(m) RETURN m",
        "MATCH (n:User) RETURN '\u{1F600}' + n.name",
    ] {
        is_cypher(text);
        cypher_uses(text);
        cypher_schema(text);
    }
}

#[test]
fn paths_and_older_forms_are_read() {
    assert_eq!(
        uses("MATCH (a:User {id: $a}), (b:User {id: $b}) MATCH p = shortestPath((a)-[:KNOWS*]-(b)) RETURN p"),
        [":User", "[:KNOWS]"]
    );
    assert_eq!(
        uses("MATCH p = shortestPath((a:User)-[:KNOWS*]-(b:User)) SET a.seen = true"),
        [":User!", "[:KNOWS]"]
    );
    assert_eq!(
        uses("MATCH (a:Station)((x)-[:LINK]->(y)){1,3}(b:Station) RETURN b"),
        [":Station", "[:LINK]"]
    );
    assert_eq!(
        uses(":auto MATCH (n:Old) CALL { WITH n DETACH DELETE n } IN TRANSACTIONS"),
        [":Old!"]
    );
    assert_eq!(uses("\u{feff}MATCH (u:User) DETACH DELETE u"), [":User!"]);
    assert_eq!(
        uses("MATCH (u:User)\r\nWHERE u.id = $id\r\nSET u.name = $name"),
        [":User!"]
    );
    assert_eq!(uses("INSERT (u:User {name: 'Ann'})"), [":User!"]);
    assert_eq!(uses("CREATE (n:User $props)"), [":User!"]);
    assert_eq!(
        uses("USING PERIODIC COMMIT 500 LOAD CSV FROM 'file:///u.csv' AS row MERGE (u:User {id: row[0]})"),
        [":User!"]
    );
    // A word that is a keyword can be a variable.
    assert_eq!(uses("MATCH (order:Order) SET order.total = 0"), [":Order!"]);
    assert_eq!(
        uses("MATCH (o:Order)-[:CONTAINS]->(i:Item) SET o.total = 0"),
        [":Order!", "[:CONTAINS]", ":Item"]
    );
}

#[test]
fn a_list_is_no_label_expression() {
    // The `|` of a list ends its condition.
    assert_eq!(
        uses("MATCH (u:User) RETURN [x IN u.friends WHERE x:Admin | x.name] AS admins"),
        [":User", ":Admin"]
    );
    assert_eq!(
        uses("MATCH p = (:User)-[:NEXT*]->() RETURN [n IN nodes(p) WHERE n:Admin | n.name] AS admins"),
        [":User", "[:NEXT]", ":Admin"]
    );
    assert_eq!(
        uses("MATCH (u:User) RETURN [(u)-[:WROTE]->(p) WHERE p:Draft | p.title] AS drafts"),
        [":User", "[:WROTE]", ":Draft"]
    );
    // A variable of `relationships(p)` is a relationship.
    assert_eq!(
        uses("MATCH p = (a:User)-[*]->(b:User) WHERE all(r IN relationships(p) WHERE r:KNOWS) RETURN p"),
        [":User", "[:KNOWS]"]
    );
    assert_eq!(
        uses("MATCH p = (:A)-[:R*]->(:B) UNWIND relationships(p) AS rel WITH rel WHERE rel:R RETURN rel"),
        [":A", "[:R]", ":B"]
    );
    // A group of labels.
    assert_eq!(
        uses("MATCH (n:(User|Admin)&!Banned) RETURN n"),
        [":User", ":Admin", ":Banned"]
    );
    assert_eq!(uses("MATCH (n:!(User|Admin)) SET n.x = 1"), [":User", ":Admin"]);
}

#[test]
fn queries_people_write_are_read_right() {
    let cases: &[(&str, &[&str])] = &[
        (
            "CALL apoc.merge.node(['User'], {id: $id}) YIELD node RETURN node",
            &[],
        ),
        (
            "LOAD CSV WITH HEADERS FROM $url AS row CALL { WITH row MERGE (u:User {id: row.id}) SET u.name = row.name } IN TRANSACTIONS OF 500 ROWS",
            &[":User!"],
        ),
        (
            "UNWIND $batch AS row MATCH (a:Account {id: row.from}) MATCH (b:Account {id: row.to}) MERGE (a)-[t:TRANSFER {ref: row.ref}]->(b) SET t.amount = row.amount",
            &[":Account", "[:TRANSFER]!"],
        ),
        (
            "MATCH (u:User {id: $id}) OPTIONAL MATCH (u)-[:WROTE]->(p:Post) OPTIONAL MATCH (p)<-[:LIKED]-(f:User) RETURN u, count(f)",
            &[":User", "[:WROTE]", ":Post", "[:LIKED]"],
        ),
        (
            "MATCH (n:User) RETURN CASE WHEN n:Admin THEN 'admin' WHEN n:Mod THEN 'mod' ELSE 'user' END AS role",
            &[":User", ":Admin", ":Mod"],
        ),
        (
            "MATCH (n:User {Admin: true, role: 'Owner'}) RETURN n {.name, Admin: n.admin, kind: 'x'}",
            &[":User"],
        ),
        (
            "CREATE (n:Item {order: 1, limit: 2, set: 3, match: 'x', end: true, delete: false})",
            &[":Item!"],
        ),
        (
            "MATCH (n:User) WHERE n.bio CONTAINS \"(x:Hidden)\" AND n.note = 'it\\'s :Secret' RETURN n",
            &[":User"],
        ),
        (
            "MATCH (n:User)\nSET n.text = '\n  MATCH (m:Ghost)\n  '\nRETURN n",
            &[":User!"],
        ),
        (
            "MATCH (n:User) // (x:Hidden)\n/* -[:SECRET]-> */ RETURN n",
            &[":User"],
        ),
        (
            "MATCH (u:`App User`)-[:`HAS ROLE`]->(r:`Role`) RETURN r",
            &[":App User", "[:HAS ROLE]", ":Role"],
        ),
        (
            "MATCH (a)-[:KNOWS|:LIKES*1..2]->(b) RETURN b",
            &["[:KNOWS]", "[:LIKES]"],
        ),
        (
            "MATCH (a:User)-[r:RATED {stars: 5}]->(m:Movie) RETURN m",
            &[":User", "[:RATED]", ":Movie"],
        ),
        (
            "MATCH (:User)-[r:RATED]->(:Movie) SET r.stars = 3",
            &[":User", "[:RATED]!", ":Movie"],
        ),
        ("MATCH (n:User:Temp) REMOVE n:Temp", &[":User!", ":Temp!"]),
        (
            "MATCH p = (a:User)-[:NEXT*]->(b:User) FOREACH (n IN nodes(p) | SET n.visited = true)",
            &[":User", "[:NEXT]"],
        ),
        ("MATCH (n:$any($labels)) SET n:$($extra) RETURN n", &[]),
        ("MATCH (n:{label} {{id: $id}}) RETURN n", &[]),
        ("MERGE (n:%s {id: $id}) SET n.name = $name", &[]),
        ("MATCH (n:User${suffix}) RETURN n", &[]),
        ("MATCH (n:{{.Label}}) RETURN n", &[]),
        ("MATCH (n:User)-[:${rel}]->(m) RETURN m", &[":User"]),
        (
            "MATCH (u:User) WHERE EXISTS { MATCH (u)-[:OWNS]->(c:Car) WHERE c.year > 2000 } RETURN u",
            &[":User", "[:OWNS]", ":Car"],
        ),
        (
            "MATCH (c:Company {id: $cid}) MERGE (u:User {id: $uid}) ON CREATE SET u.name = $name, c.size = c.size + 1",
            &[":Company!", ":User!"],
        ),
        (
            "MATCH (a:User), (b:Group) SET a.admin = b:Admins",
            &[":User!", ":Group", ":Admins"],
        ),
        (
            "MATCH (u:User)-[r:SESSION]->(s:Session) WHERE s.expired DELETE r, s",
            &[":User", "[:SESSION]!", ":Session!"],
        ),
        (
            "MATCH (a:User {id: 1}) CREATE (a)-[:POSTED]->(:Post {text: $t})",
            &[":User", "[:POSTED]!", ":Post!"],
        ),
        (
            "MATCH p = (a:City)-[:ROAD*]->(b:City) RETURN reduce(d = 0, r IN relationships(p) | d + r.km) AS km",
            &[":City", "[:ROAD]"],
        ),
        (
            "MATCH (u:User) RETURN u {.name, posts: [(u)-[:WROTE]->(p:Post) | p {.title}]}",
            &[":User", "[:WROTE]", ":Post"],
        ),
        // The labels that `WHERE` asks of `n` are those of what `SET` changes.
        ("MATCH (n) WHERE n:Admin OR n:Mod SET n.x = 1", &[":Admin!", ":Mod!"]),
        ("MATCH (n:User) RETURN n; MATCH (n:Post) DELETE n", &[":User", ":Post!"]),
        ("EXPLAIN CREATE (n:User)", &[":User!"]),
        ("MATCH (n:`a;b`) RETURN n", &[":a;b"]),
        ("MATCH (a)-[:SET]->(b) RETURN b", &["[:SET]"]),
        (
            "MATCH (a:Person WHERE a.age > 30)-[:KNOWS]->(b) RETURN b",
            &[":Person", "[:KNOWS]"],
        ),
        ("MATCH (n IS Person|Robot) RETURN n", &[":Person", ":Robot"]),
        (
            "MATCH (u:User) RETURN COLLECT { MATCH (u)-[:WROTE]->(p:Post) RETURN p.title } AS titles",
            &[":User", "[:WROTE]", ":Post"],
        ),
        (
            "MATCH (u:User {id: $id}) FOREACH (tag IN $tags | MERGE (t:Tag {name: tag}) MERGE (u)-[:TAGGED]->(t))",
            &[":User", ":Tag!", "[:TAGGED]!"],
        ),
        ("USE shop MATCH (p:Product) SET p.price = 1", &[":Product!"]),
        (
            "MATCH (n:User) WHERE n.age IS :: INTEGER NOT NULL RETURN n",
            &[":User"],
        ),
        ("MATCH (n:User) RETURN {a: 1, b: n:Admin}", &[":User", ":Admin"]),
        ("MATCH (n:User {id: {id}}) SET n.name = {name}", &[":User!"]),
        ("MATCH (n:User) RETURN n ORDER BY n:Admin DESC", &[":User", ":Admin"]),
        (
            "MATCH (u:User) CALL (u) { MATCH (u)-[:OWNS]->(c:Car) DELETE c } RETURN u",
            &[":User", "[:OWNS]", ":Car!"],
        ),
        (
            "MERGE (a:User {id: 1})-[:FOLLOWS]->(b:User {id: 2})",
            &[":User!", "[:FOLLOWS]!"],
        ),
        ("MATCH (:User)-[r]->(:Spam) DETACH DELETE r", &[":User", ":Spam"]),
        ("MATCH (n:User) WHERE n[$key] = $value RETURN n", &[":User"]),
        (
            "CALL db.index.vector.queryNodes('docs', 5, $v) YIELD node SET node.hit = true",
            &[],
        ),
    ];
    for (text, want) in cases {
        assert_eq!(uses(text), *want, "{text}");
    }
    // SQL that names bind parameters gives no labels.
    assert_eq!(
        uses("WITH ids(id) AS (VALUES (:first), (:second)) DELETE FROM items USING ids WHERE items.id = ids.id"),
        Vec::<String>::new()
    );
}

#[test]
fn what_a_script_says_with_the_scope_of_its_variables() {
    assert_eq!(
        schema("MATCH (n:User) WITH count(n) AS c MATCH (n:Post), (t:Tag) MERGE (n)-[:TAGGED]->(t)"),
        ["0: [:TAGGED] (from :Post, to :Tag)"]
    );
    assert_eq!(
        schema("MATCH (n:User) WITH count(n) AS c MATCH (n:Post) SET n.archived = true"),
        ["0: :Post (archived BOOLEAN)"]
    );
    assert_eq!(
        schema("MERGE (u:User {id: 1}) ON CREATE SET u.name = 'Ann', u.score = 1.5"),
        ["0: :User (id INTEGER, name STRING, score FLOAT)"]
    );
    assert_eq!(
        schema("UNWIND $rows AS row MERGE (u:User {id: row.id}) SET u.name = row.name"),
        ["0: :User (id, name)"]
    );
    assert_eq!(
        schema("MATCH (u:User) SET u.admins = size([n IN u.friends WHERE n:Admin | n])"),
        ["0: :User (admins)"]
    );
    // A query that only reads says nothing.
    assert_eq!(
        schema("MATCH (u:User) WHERE (u)-[:OWNS]->(:Car {color: 'red'}) RETURN u"),
        Vec::<String>::new()
    );
    assert_eq!(
        schema(
            "CREATE (a:User {name: 'A'})-[:FOLLOWS {since: 2020}]->(b:User {name: 'B'})-[:LIKES]->(m:Movie {title: 'Up', year: 2009})"
        ),
        [
            "0: :User (name STRING)",
            "0: :Movie (title STRING, year INTEGER)",
            "0: [:FOLLOWS] (since INTEGER, from :User, to :User)",
            "0: [:LIKES] (from :User, to :Movie)",
        ]
    );
    assert_eq!(
        schema("CREATE (a:User {id: 1}), (b:Group {id: 2}), (a)-[:MEMBER_OF]->(b)"),
        [
            "0: :User (id INTEGER)",
            "0: :Group (id INTEGER)",
            "0: [:MEMBER_OF] (from :User, to :Group)",
        ]
    );
    // What a later statement adds, the kind of a property, is said.
    assert_eq!(
        schema("CREATE (:User {id: $id});\nCREATE (:User {id: 1});\nCREATE (:User {id: 2})"),
        ["0: :User (id)", "1: :User (id INTEGER)"]
    );
}

#[test]
fn more_constraints_and_indexes() {
    let cases: &[(&str, &[&str])] = &[
        (
            "CREATE VECTOR INDEX docs IF NOT EXISTS FOR (d:Doc) ON (d.embedding) OPTIONS { indexConfig: { `vector.dimensions`: 768, `vector.similarity_function`: 'euclidean', `vector.hnsw.m`: 16 } }",
            &["0: :Doc (embedding, index(embedding) using vector docs with dimensions = 768, similarity = euclidean, hnsw.m = 16)"],
        ),
        (
            "CREATE CONSTRAINT FOR ()-[r:PAID]->() REQUIRE r.tx IS RELATIONSHIP UNIQUE",
            &["0: [:PAID] (tx, unique(tx))"],
        ),
        (
            "CREATE CONSTRAINT FOR (n:Item) REQUIRE n.price IS :: INTEGER | FLOAT",
            &["0: :Item (price INTEGER | FLOAT)"],
        ),
        (
            "CREATE CONSTRAINT IF NOT EXISTS ON (b:Book) ASSERT exists(b.isbn)",
            &["0: :Book (isbn not null)"],
        ),
        (
            "CREATE CONSTRAINT movie_key FOR (m:Movie) REQUIRE (m.title, m.year) IS NODE KEY OPTIONS {indexProvider: 'range-1.0'}",
            &["0: :Movie (title not null, year not null, primary(title, year) movie_key with indexProvider = range-1.0)"],
        ),
        (
            "CREATE TEXT INDEX rev_text FOR ()-[r:REVIEWED]-() ON (r.summary)",
            &["0: [:REVIEWED] (summary, index(summary) using text rev_text)"],
        ),
        (
            "CREATE INDEX $name FOR (n:User) ON (n.email)",
            &["0: :User (email, index(email))"],
        ),
        (
            "CREATE FULLTEXT INDEX bodies FOR (n:Post|Comment) ON EACH [n.body] OPTIONS {indexConfig: {`fulltext.analyzer`: 'english', `fulltext.eventually_consistent`: true}}",
            &[
                "0: :Post (body, index(body) using fulltext bodies with analyzer = english, eventually_consistent = true)",
                "0: :Comment (body, index(body) using fulltext bodies with analyzer = english, eventually_consistent = true)",
            ],
        ),
        ("DROP INDEX user_email IF EXISTS", &["0:  drop key user_email"]),
        // The constraint was on a relationship type, not on a label.
        (
            "DROP CONSTRAINT ON ()-[r:LIKED]-() ASSERT exists(r.day)",
            &["0: [:LIKED] drop key "],
        ),
        (
            "CREATE INDEX ON :`Big Label`(name)",
            &["0: :Big Label (name, index(name))"],
        ),
        (
            "CREATE INDEX rated_at FOR ()-[r:RATED]->() ON (r.at)",
            &["0: [:RATED] (at, index(at) rated_at)"],
        ),
    ];
    for (text, want) in cases {
        assert_eq!(schema(text), *want, "{text}");
    }
}

#[test]
fn lines_of_a_script_and_what_stands_in_front() {
    assert_eq!(
        schema("// header\n\n/* block\n comment */\nCREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE;\nCREATE INDEX FOR (u:User) ON (u.name)"),
        ["4: :User (id, unique(id))", "5: :User (name, index(name))"]
    );
    assert_eq!(
        schema("CREATE (:Note {text: 'a\nb'});\nCREATE (:Tag {name: 'x'})"),
        ["0: :Note (text STRING)", "2: :Tag (name STRING)"]
    );
    assert_eq!(
        schema("\u{feff}CREATE CONSTRAINT FOR (u:User) REQUIRE u.id IS UNIQUE;\nCREATE INDEX FOR (u:User) ON (u.name)"),
        ["0: :User (id, unique(id))", "1: :User (name, index(name))"]
    );
    assert_eq!(
        schema("CREATE (:A {x: 1});\r\nCREATE (:B {y: 2});\r\n\r\nCREATE (:C {z: 3})"),
        ["0: :A (x INTEGER)", "1: :B (y INTEGER)", "3: :C (z INTEGER)"]
    );
}

#[test]
fn odd_tables_of_kuzu() {
    // A column may be called like a keyword.
    assert_eq!(
        schema("CREATE NODE TABLE T(default STRING, id INT64, PRIMARY KEY (id))"),
        ["0: :T (default STRING null, id INT64 not null, primary(id))"]
    );
    assert_eq!(
        schema("CREATE NODE TABLE T(primary STRING, PRIMARY KEY (primary))"),
        ["0: :T (primary STRING not null, primary(primary))"]
    );
    // A typo is no column.
    assert_eq!(
        schema("CREATE NODE TABLE T(id INT64, PRIMARY(id))"),
        ["0: :T (id INT64 null)"]
    );
    assert_eq!(
        schema("CREATE NODE TABLE User(id INT64 PRIMARY KEY);\nALTER TABLE User ADD PRIMARY KEY (id)"),
        [
            "0: :User (id INT64 not null, primary(id))",
            "1: unread :User: ALTER TABLE that is not understood",
        ]
    );
    assert_eq!(
        schema("CREATE NODE TABLE Product(id SERIAL PRIMARY KEY, price DECIMAL(10, 2), dims STRUCT(w INT64, h INT64), tags STRING[], emb FLOAT[384], meta MAP(STRING, STRING))"),
        ["0: :Product (id SERIAL not null, price DECIMAL(10, 2) null, dims STRUCT(w INT64, h INT64) null, tags STRING[] null, emb FLOAT[384] null, meta MAP(STRING, STRING) null, primary(id))"]
    );
    assert_eq!(
        schema(
            "CREATE NODE TABLE User(name STRING PRIMARY KEY);\nALTER TABLE User ADD IF NOT EXISTS age INT64 DEFAULT 0"
        ),
        [
            "0: :User (name STRING not null, primary(name))",
            "1: :User add age INT64 null default 0",
        ]
    );
    assert_eq!(
        schema("CREATE REL TABLE GROUP IF NOT EXISTS Knows(FROM User TO User, FROM User TO City)"),
        ["0: [:Knows] if missing (from :User, to :User, to :City)"]
    );
    // The table is as it was made, whatever the case of the `ALTER`.
    assert_eq!(
        schema("CREATE REL TABLE Follows(FROM User TO User);\nALTER TABLE follows ADD since DATE")[1..],
        ["1: [:Follows] add since DATE null"]
    );
}
