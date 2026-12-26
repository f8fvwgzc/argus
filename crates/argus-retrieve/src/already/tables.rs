//! The tables of a project that are closest to a request, by their names.

use super::{is_filler, mark, Part, Request};
use crate::near_tables::{is_usual_column, one_line, place_of, table_line, words};
use anyhow::Result;
use argus_core::schema::{compared, is_graph_name, last_part, Schema, Table};
use argus_core::table_id_in;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// Tables shown with their columns and their place.
const SHOWN: usize = 3;
/// Columns of one of them, and of one that the request names.
const COLUMNS: usize = 8;
const COLUMNS_OF_NAMED: usize = 30;
/// Names of the other tables at most. More of them say nothing.
const NAMES: usize = 60;
/// What a shared word of a column counts beside one of the name.
const COLUMN_WEIGHT: f64 = 0.3;

/// Only a database is meant by these.
const DATABASE: [&str; 13] = [
    "database",
    "db",
    "sql",
    "postgres",
    "postgresql",
    "mysql",
    "mariadb",
    "sqlite",
    "pgvector",
    "neo4j",
    "cypher",
    "supabase",
    "erd",
];
/// Besides a table of a database, these can mean one on a page ...
const TABLE: [&str; 2] = ["table", "column"];
/// Beside its name these say that a label or a type of a graph database is meant.
const OF_A_GRAPH: [&str; 2] = ["label", "relationship"];
const ON_A_PAGE: [&str; 19] = [
    "page",
    "view",
    "component",
    "ui",
    "frontend",
    "sort",
    "sortable",
    "css",
    "html",
    "markdown",
    "screen",
    "dashboard",
    "button",
    "render",
    "width",
    "layout",
    "header",
    "footer",
    "cell",
];
/// ... and these the form of a message or a move to another version.
const SCHEMA: [&str; 2] = ["schema", "migration"];
const OF_A_MESSAGE: [&str; 9] = [
    "zod",
    "yup",
    "json",
    "graphql",
    "openapi",
    "xml",
    "validation",
    "avro",
    "protobuf",
];
/// A question to a database.
const QUERY: [&str; 1] = ["query"];
/// Something is to be stored, perhaps in a table.
const STORING: [&str; 11] = [
    "store",
    "stored",
    "storing",
    "save",
    "saved",
    "saving",
    "persist",
    "persisted",
    "record",
    "recorded",
    "recording",
];
/// Said of data, and as often of something else.
const KEEPING: [&str; 12] = [
    "keep",
    "remember",
    "log",
    "track",
    "history",
    "field",
    "property",
    "attribute",
    "embedding",
    "vector",
    "label",
    "relationship",
];

/// The words that call something a table, a label or a part of one.
pub(crate) const WORDS: &str = "table column label relationship";

/// How much of a table's name a request has to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Needs {
    /// One word of it: the request is about the database, and the names of all
    /// tables say something too.
    Word,
    /// One word of it: something is to be stored, and where is not said.
    Hint,
    /// Two of its words.
    Two,
    /// It has to be written as in the schema (`audit_log`).
    Written,
}

/// Whether the table a request speaks of is one on a page. A word that a table of
/// the project has in its name does not say so (`dashboard_summary`).
pub(super) fn is_on_a_page(request: &Request, tables: &BTreeSet<&str>) -> bool {
    request.says_one(&TABLE) && ON_A_PAGE.iter().any(|w| request.has(w) && !tables.contains(w))
}

fn needs(request: &Request, tables: &BTreeSet<&str>) -> Needs {
    let schema = request.says_one(&SCHEMA);
    let table = request.says_one(&TABLE);
    if request.says_one(&DATABASE)
        || (schema && !request.has_any(&OF_A_MESSAGE))
        || (table && !is_on_a_page(request, tables))
    {
        Needs::Word
    } else if request.says_one(&STORING) {
        Needs::Hint
    } else if schema || table || request.says_one(&KEEPING) {
        Needs::Two
    } else {
        Needs::Written
    }
}

/// The words of a table's name that say something: not `v2`, not `of`.
fn name_words(table: &Table) -> Vec<String> {
    let mut all = words(last_part(&table.name));
    let is_version = |w: &String| {
        w.strip_prefix('v')
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
    };
    all.retain(|w| !is_version(w));
    all
}

struct Known<'a> {
    /// In the graph.
    id: String,
    table: &'a Table,
    name: Vec<String>,
    columns: BTreeSet<String>,
}

struct Found<'a> {
    id: String,
    table: &'a Table,
    /// The request means this one and says so: `audit_log`, "the webhooks table".
    is_named: bool,
    /// It has the name as the schema writes it.
    is_written: bool,
    /// It says `table` beside the name.
    is_said: bool,
    score: f64,
    /// Where a copy of the schema file has the same table.
    copies: Vec<&'a Table>,
}

/// The tables with a name. One that is put together when the program runs
/// (`${prefix}orders`) has none to show.
fn known(schema: &Schema) -> Vec<Known<'_>> {
    let tables = schema.databases.iter().flat_map(|d| {
        let database = d.id();
        d.tables.iter().map(move |t| (table_id_in(&database, &t.name), t))
    });
    tables
        .filter(|(_, table)| !table.name.contains(['$', '{', '%', '<']))
        .map(|(id, table)| {
            let columns = table.columns.iter().filter(|c| !is_usual_column(&c.name));
            Known {
                id,
                table,
                name: name_words(table),
                columns: columns.flat_map(|c| words(&c.name)).collect(),
            }
        })
        .collect()
}

/// The tables the request speaks of, the closest first. The same request and
/// schema give the same order.
fn found<'a>(known: &[Known<'a>], request: &Request, needs: Needs) -> Vec<Found<'a>> {
    // How many tables have each word, in their name or in a column.
    let mut tables_with: BTreeMap<&str, f64> = BTreeMap::new();
    for one in known {
        let all: BTreeSet<&str> = one.name.iter().chain(&one.columns).map(String::as_str).collect();
        for word in all {
            *tables_with.entry(word).or_insert(0.0) += 1.0;
        }
    }
    let rarity = |w: &str| (1.0 + known.len() as f64 / tables_with.get(w).copied().unwrap_or(1.0)).ln();
    let tells = |w: &&String| {
        let is_of = |words: &[&str]| words.contains(&w.as_str());
        !(is_filler(w) || is_of(&TABLE) || is_of(&SCHEMA) || is_of(&STORING))
    };
    let mut out: Vec<Found> = Vec::new();
    for one in known {
        let distinct: BTreeSet<&String> = one.name.iter().collect();
        let hits: Vec<&String> = distinct
            .iter()
            .copied()
            .filter(|w| request.has(w))
            .filter(tells)
            .collect();
        // `updates`, `uses`: a word that says nothing alone is a name beside `table`.
        let beside = |word: &str| {
            let word = word.to_string();
            let word = std::slice::from_ref(&word);
            request.says(&[&one.name[..], word].concat()) || request.says(&[word, &one.name[..]].concat())
        };
        let of_a_graph = OF_A_GRAPH.iter().filter(|_| is_graph_name(&one.table.name));
        let is_said = !one.name.is_empty() && TABLE.iter().chain(of_a_graph).any(|w| beside(w));
        let is_enough = match needs {
            Needs::Word | Needs::Hint => !hits.is_empty(),
            Needs::Two => hits.len() > 1,
            Needs::Written => false,
        };
        let is_written = request.writes(last_part(&one.table.name));
        if !(is_enough || is_written || is_said) {
            continue;
        }
        let covered = hits.len() as f64 / distinct.len().max(1) as f64;
        let by_name: f64 = hits.iter().map(|w| rarity(w)).sum();
        let in_columns = one.columns.iter().filter(|w| !distinct.contains(w) && request.has(w));
        let by_columns: f64 = in_columns.filter(tells).map(|w| rarity(w)).sum();
        out.push(Found {
            id: one.id.clone(),
            table: one.table,
            is_named: is_written || is_said,
            is_written,
            is_said,
            score: by_name * (0.5 + 0.5 * covered) + COLUMN_WEIGHT * by_columns,
            copies: Vec::new(),
        });
    }
    // Tables of one name stand together, the one that is described best first.
    let mut best: BTreeMap<String, f64> = BTreeMap::new();
    for one in &out {
        let score = best.entry(compared(&one.table.name)).or_insert(one.score);
        *score = score.max(one.score);
    }
    let score = |f: &Found| best[&compared(&f.table.name)];
    let place = |f: &Found<'a>| (compared(&f.table.name), Reverse(f.table.columns.len()), &f.table.place);
    out.sort_by(|a, b| {
        (b.is_named.cmp(&a.is_named))
            .then(score(b).total_cmp(&score(a)))
            .then_with(|| place(a).cmp(&place(b)))
    });
    with_copies(out)
}

/// A table that a request names.
pub(crate) struct Named<'a> {
    /// In the graph.
    pub id: String,
    pub table: &'a Table,
    /// The request calls it a table: "the webhooks table".
    pub is_said: bool,
}

/// The tables that a request names, each once and the best described first. `Sort the orders
/// table of the page` means what is on that page, whatever table has the name.
pub(crate) fn named<'a>(schema: &'a Schema, request: &str) -> Vec<Named<'a>> {
    let (known, request) = (known(schema), Request::new(request));
    let is_of_a_page = is_on_a_page(&request, &words_of(&known));
    let found = found(&known, &request, Needs::Written).into_iter();
    let named = found.map(|f| (f.is_said && !is_of_a_page, f));
    let named = named.filter(|(is_said, f)| *is_said || f.is_written);
    let named = named.map(|(is_said, f)| Named {
        id: f.id,
        table: f.table,
        is_said,
    });
    named.collect()
}

/// The words that the names of these tables have.
fn words_of<'a>(known: &'a [Known]) -> BTreeSet<&'a str> {
    known.iter().flat_map(|k| &k.name).map(String::as_str).collect()
}

/// The same table of a schema file that is there twice is one, with both places.
fn with_copies(found: Vec<Found<'_>>) -> Vec<Found<'_>> {
    let names = |t: &Table| -> Vec<String> { t.columns.iter().map(|c| compared(&c.name)).collect() };
    let is_same = |a: &Table, b: &Table| {
        compared(&a.name) == compared(&b.name)
            && a.certain == b.certain
            && !a.columns.is_empty()
            && names(a) == names(b)
    };
    let mut out: Vec<Found> = Vec::new();
    for one in found {
        match out.iter_mut().find(|o| is_same(o.table, one.table)) {
            Some(first) => first.copies.push(one.table),
            None => out.push(one),
        }
    }
    out
}

impl Found<'_> {
    /// The table with its columns, where it is made, and the class that stands
    /// for it when that is in another file.
    fn line(&self) -> String {
        let table = self.table;
        let most = if self.is_named { COLUMNS_OF_NAMED } else { COLUMNS };
        let mut line = table_line(table, most);
        for copy in &self.copies {
            let at = place_of(copy);
            line.push_str(&format!(" and {}:{}", one_line(&at.file), at.line));
        }
        if let Some(class) = table.models.iter().find(|m| m.file != table.place.file) {
            line.push_str(&format!(", class at {}:{}", one_line(&class.file), class.line));
        }
        line
    }

    fn mark(&self, is_cut: bool) -> String {
        let what = if is_cut { "first columns of table" } else { "table" };
        mark(what, &compared(&self.table.name))
    }

    /// The mark of its line.
    fn tells(&self) -> String {
        self.mark(!self.is_named && self.table.columns.len() > COLUMNS)
    }

    /// Whether a conversation knows what the line says. The first columns are
    /// not enough for a request that names the table.
    fn is_known(&self, told: &BTreeSet<String>) -> bool {
        told.contains(&self.mark(false)) || (!self.is_named && told.contains(&self.mark(true)))
    }
}

/// The lines of some tables, each with its marks. Behind a table that the request names
/// stands who writes and reads it. In several databases a table can have the same name,
/// and which of them a query means is not known: then that is said once.
fn lines(found: &[&Found], users: &Users) -> Result<Vec<(String, Vec<String>)>> {
    let of_each = found.iter().map(|f| match f.is_named {
        true => users(&f.id, f.table),
        false => Ok(String::new()),
    });
    let of_each = of_each.collect::<Result<Vec<String>>>()?;
    let is_like = |a: usize, b: usize| {
        compared(&found[a].table.name) == compared(&found[b].table.name) && of_each[a] == of_each[b]
    };
    let mut out = Vec::new();
    for (i, f) in found.iter().enumerate() {
        let is_first = i == 0 || !is_like(i - 1, i);
        let is_last = i + 1 == found.len() || !is_like(i, i + 1);
        let is_alone = is_first && is_last;
        let behind = if is_alone { of_each[i].as_str() } else { "" };
        out.push((format!("{}{behind}", f.line()), vec![f.tells()]));
        if let (false, true, Some(users)) = (is_alone, is_last, of_each[i].strip_prefix(", ")) {
            let line = format!("- {}, whichever of these it is: {users}", one_line(&f.table.name));
            out.push((line, vec![f.tells()]));
        }
    }
    Ok(out)
}

/// Who writes and reads the table with this id: `, written by Orders.save`.
pub(super) type Users<'a> = dyn Fn(&str, &Table) -> Result<String> + 'a;

/// What the section says about tables: nothing when the request is not about
/// data, or when it is about a table the project does not have by any word. A
/// table that was `told` with its columns is not shown again, and the names of
/// all are told once.
pub(super) fn parts(schema: &Schema, request: &Request, told: &BTreeSet<String>, users: &Users) -> Result<Vec<Part>> {
    let known = known(schema);
    if known.is_empty() {
        return Ok(Vec::new());
    }
    let needs = needs(request, &words_of(&known));
    let mut found = found(&known, request, needs);
    let is_named = found.first().is_some_and(|f| f.is_named);
    if is_named {
        found.retain(|f| f.is_named);
    }
    found.truncate(SHOWN);
    let all: BTreeSet<String> = known.iter().map(|k| compared(&k.table.name)).collect();
    let mut out: Vec<Part> = Vec::new();
    let new: Vec<&Found> = found.iter().filter(|f| !f.is_known(told)).collect();
    if !new.is_empty() {
        out.push(Part {
            title: match (is_named, new.len()) {
                (true, 1) => "The table this request names:".to_string(),
                (true, _) => "The tables this request names:".to_string(),
                (false, _) => format!("Tables whose names are closest to this request ({} in all):", all.len()),
            },
            lines: lines(&new, users)?,
        });
    }
    // Who names the table needs no list, and neither does who only speaks of the database
    // (`the sqlite tests are slow`): something is to be done with a table or a query.
    let (database, makes) = (request.says_one(&DATABASE), request.makes());
    let of_tables = request.says_one(&TABLE) && (makes || database);
    let of_data = database && (request.does_one(&STORING) || makes && request.says_one(&QUERY));
    let of_all = mark("tables", "by name");
    if needs == Needs::Word && !is_named && (of_tables || of_data) && !told.contains(&of_all) {
        let shown: BTreeSet<String> = found.iter().map(|f| compared(&f.table.name)).collect();
        let others = others(&known, &shown);
        if !others.is_empty() && others.len() <= NAMES {
            let label = if found.is_empty() { "Tables" } else { "Other tables" };
            out.push(Part {
                title: String::new(),
                lines: vec![(format!("{label}: {}", others.join(", ")), vec![of_all])],
            });
        }
    }
    Ok(out)
}

/// The names of the tables that are not shown, each once.
fn others(known: &[Known], shown: &BTreeSet<String>) -> Vec<String> {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for one in known {
        let key = compared(&one.table.name);
        if !shown.contains(&key) {
            names.entry(key).or_insert_with(|| one_line(&one.table.name));
        }
    }
    // What a graph has stands behind the tables of SQL.
    let (graph, sql): (Vec<String>, Vec<String>) = names.into_values().partition(|n| is_graph_name(n));
    sql.into_iter().chain(graph).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::schema::{ColumnDef, Database, Place};

    fn table(name: &str, columns: &str) -> Table {
        let column = |name: &str| ColumnDef {
            name: name.to_string(),
            certain: true,
            ..ColumnDef::default()
        };
        Table {
            name: name.to_string(),
            columns: columns.split_whitespace().map(column).collect(),
            place: place(&format!("db/{}.sql", last_part(name).trim_matches([':', '[', ']']))),
            certain: true,
            ..Table::default()
        }
    }

    fn place(file: &str) -> Place {
        Place {
            file: file.to_string(),
            line: 1,
            what: String::new(),
        }
    }

    fn schema(tables: Vec<Table>) -> Schema {
        Schema {
            databases: vec![Database {
                name: "db".to_string(),
                tables,
                ..Database::default()
            }],
        }
    }

    /// A shop whose tables were made one by one.
    fn shop() -> Schema {
        schema(vec![
            table("accounts", "id email display_name created_at"),
            table("account_aliases", "id account_id alias created_at"),
            table("orders", "id account_id status placed_at"),
            table("order_lines", "order_id product_id quantity unit_price"),
            table("products", "id title unit_price"),
            table("audit_log", "id account_id action payload created_at"),
            table(
                "llm_requests",
                "id account_id model input_tokens output_tokens created_at",
            ),
            table("dashboard_summary", "day orders_count revenue"),
            table("updates", "id body"),
        ])
    }

    fn said(schema: &Schema, request: &str) -> Vec<String> {
        said_after(schema, request, &mut BTreeSet::new())
    }

    /// The lines for a conversation that was told some things, and is told these.
    fn said_after(schema: &Schema, request: &str, told: &mut BTreeSet<String>) -> Vec<String> {
        let mut out = Vec::new();
        for part in parts(schema, &Request::new(request), told, &|_, _| Ok(String::new())).unwrap() {
            out.extend(Some(part.title).filter(|t| !t.is_empty()));
            for (line, tells) in part.lines {
                assert!(!tells.is_empty(), "{line}");
                out.push(line);
                told.extend(tells);
            }
        }
        out
    }

    /// The tables that get a line, in their order.
    fn shown(schema: &Schema, request: &str) -> Vec<String> {
        let lines = said(schema, request).into_iter();
        let rows = lines.filter_map(|l| Some(l.strip_prefix("- ")?.split_once('(')?.0.to_string()));
        rows.collect()
    }

    #[test]
    fn a_request_for_a_new_table_brings_the_closest_and_the_names_of_all() {
        assert_eq!(
            said(&shop(), "We need a table that maps a short alias to an account"),
            [
                "Tables whose names are closest to this request (9 in all):",
                "- account_aliases(id, account_id, alias, created_at) db/account_aliases.sql:1",
                "- accounts(id, email, display_name, created_at) db/accounts.sql:1",
                "Other tables: audit_log, dashboard_summary, llm_requests, order_lines, orders, products, updates",
            ]
        );
        // No word of it is there: then the names are what can be said.
        assert_eq!(
            said(&shop(), "add a table for the members of the club"),
            ["Tables: account_aliases, accounts, audit_log, dashboard_summary, llm_requests, order_lines, orders, products, updates"]
        );
    }

    #[test]
    fn what_a_conversation_was_told_is_not_told_again() {
        let mut told = BTreeSet::new();
        assert_eq!(
            said_after(
                &shop(),
                "We need a table that maps a short alias to an account",
                &mut told
            )
            .len(),
            4
        );
        // The names of all are known, and so are these two with their columns.
        assert!(said_after(&shop(), "make another table for the alias of an account", &mut told).is_empty());
        assert_eq!(
            said_after(&shop(), "and a table for the lines of an order", &mut told),
            [
                "Tables whose names are closest to this request (9 in all):",
                "- order_lines(order_id, product_id, quantity, unit_price) db/order_lines.sql:1",
                "- orders(id, account_id, status, placed_at) db/orders.sql:1",
            ]
        );
        assert!(said_after(&shop(), "add a column to the orders table", &mut told).is_empty());
        // Of a wide table only the first columns were shown, until it is named.
        let wide = schema(vec![table("rooms", "a b c d e f g h i j"), table("beds", "id")]);
        let mut told = BTreeSet::new();
        let first = said_after(&wide, "a table for the guests of a room", &mut told);
        assert_eq!(first[1], "- rooms(a, b, c, d, e, f, g, h, +2 more) db/rooms.sql:1");
        assert!(said_after(&wide, "a table for the keys of a room", &mut told).is_empty());
        let named = said_after(&wide, "add a column to the rooms table", &mut told);
        assert_eq!(named[1], "- rooms(a, b, c, d, e, f, g, h, i, j) db/rooms.sql:1");
        assert!(said_after(&wide, "add an index to the rooms table", &mut told).is_empty());
    }

    #[test]
    fn a_table_that_is_named_stands_alone_and_with_its_columns() {
        for request in [
            "add a column for the region to the orders table",
            "extend `orders` by a region",
            "the table orders needs an index",
        ] {
            assert_eq!(
                said(&shop(), request),
                [
                    "The table this request names:",
                    "- orders(id, account_id, status, placed_at) db/orders.sql:1"
                ],
                "{request}"
            );
        }
        assert_eq!(shown(&shop(), "write the ip address to audit_log too"), ["audit_log"]);
        // `update` is a word of many requests, and here the name of a table.
        assert_eq!(shown(&shop(), "clean the updates table"), ["updates"]);
        assert!(shown(&shop(), "update the readme").is_empty());
    }

    #[test]
    fn what_is_to_be_stored_brings_the_tables_it_may_belong_to() {
        assert_eq!(
            shown(&shop(), "store how many tokens each llm request used"),
            ["llm_requests"]
        );
        assert_eq!(
            shown(&shop(), "the audit log should also keep the ip address"),
            ["audit_log"]
        );
        // One word is not enough for what is only kept.
        assert!(shown(&shop(), "keep the order of the imports").is_empty());
    }

    #[test]
    fn a_table_on_a_page_is_no_table_of_the_database() {
        for request in [
            "show the products in a table with sortable columns",
            "the table header of the page is cut off",
            "add a zod schema for the form",
            "migrate the hook to the new api",
            "thanks, commit this",
            "why is the build slow",
        ] {
            assert!(said(&shop(), request).is_empty(), "{request}");
        }
        // The word is in the name of a table.
        assert_eq!(
            shown(&shop(), "we need a table for the numbers of the dashboard"),
            ["dashboard_summary"]
        );
    }

    #[test]
    fn a_question_about_the_tables_gets_them() {
        assert_eq!(said(&shop(), "which tables does the database have").len(), 1);
        assert_eq!(shown(&shop(), "what is in the products table?"), ["products"]);
        assert!(said(&Schema::default(), "which tables does the database have").is_empty());
    }

    #[test]
    fn names_that_are_no_names_are_left_out_and_many_are_not_listed() {
        let assembled = schema(vec![table("${prefix}orders", "id"), table("orders", "id")]);
        assert_eq!(
            said(&assembled, "add a table for the orders of last year"),
            [
                "Tables whose names are closest to this request (1 in all):",
                "- orders(id) db/orders.sql:1"
            ]
        );
        let many = schema((0..80).map(|i| table(&format!("thing{i}x"), "id")).collect());
        assert!(said(&many, "add a table for the members").is_empty());
    }

    #[test]
    fn labels_of_a_graph_stand_behind_the_tables_of_sql() {
        let both = schema(vec![
            table(":Person", "name"),
            table("[:FOLLOWS]", "since"),
            table("sessions", "id"),
        ]);
        assert_eq!(
            said(&both, "add a table for the invoices"),
            ["Tables: sessions, :Person, [:FOLLOWS]"]
        );
        assert_eq!(shown(&both, "store the birthday of a person in neo4j"), [":Person"]);
    }

    #[test]
    fn the_class_of_a_table_is_told_when_it_is_in_another_file() {
        let mut orders = table("orders", "id");
        orders.models = vec![place("app/models.py")];
        assert_eq!(
            said(&schema(vec![orders]), "add a column to the orders table")[1],
            "- orders(id) db/orders.sql:1, class at app/models.py:1"
        );
    }
}
