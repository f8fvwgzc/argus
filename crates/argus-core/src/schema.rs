//! The database a repository describes, in one form for every stack.
//!
//! A reader of one language or framework returns [`SchemaSite`]s: what one
//! statement or one model class of one file says, as it is written. The
//! resolver replays them, in the order the files run, into a [`Schema`].
//! Nothing after that knows a language, a framework or a database product.
//!
//! What cannot be read with certainty is marked (`certain: false`) or stands as
//! [`SchemaOp::Unread`]; it is never guessed and never left out silently.

use serde::{Deserialize, Serialize};

/// What kind of text a site comes from. Where several describe one table, the
/// first of this list says what the database has, the others how code sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaSource {
    /// A step of a chain of migrations: it changes what the steps before left.
    #[default]
    Migration,
    /// The whole schema as it should be (`schema.sql`, `schema.prisma`).
    Snapshot,
    /// A class, struct or table object in code (an entity, `pgTable(...)`).
    Model,
}

/// One thing one place in a file says about the schema.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SchemaSite {
    pub id: String,
    /// The symbol it is written in (the model class, the migration function,
    /// the document of a SQL file).
    pub symbol_id: String,
    pub file_path: String,
    pub line: i64,
    pub end_line: i64,
    /// Its place among the sites of its file, from 0: statements run in order.
    pub seq: i64,
    pub source: SchemaSource,
    /// False when it may not happen, or not like this: behind a condition, a
    /// name assembled from variables, a table name made from a class name.
    pub certain: bool,
    /// What the migration calls itself, when the order of the steps is written in
    /// the files and not in their names (Alembic's `revision`, `app.0002_name`
    /// for Django); "" otherwise.
    pub step: String,
    /// The steps it names as the ones before it.
    pub after: Vec<String>,
    pub op: SchemaOp,
}

/// A table is named as it is written, without quotes, with its schema in front
/// when one is written (`auth.users`). Names are compared without case.
///
/// A graph database has node labels and relationship types where SQL has
/// tables, and they are tables here: the label `User` is the table `:User`
/// ([`graph_label`]) and the type `FOLLOWS` the table `[:FOLLOWS]`
/// ([`graph_relation`]). Their properties are columns. They keep their case, and
/// no graph name is ever the same as the name of a SQL table ([`compared`]).
/// A label or a type needs no statement that creates it, so every
/// [`SchemaOp::CreateTable`] of one that is there already adds to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SchemaOp {
    CreateTable(TableDef),
    DropTable {
        table: String,
    },
    RenameTable {
        table: String,
        to: String,
    },
    AddColumn {
        table: String,
        column: ColumnDef,
    },
    DropColumn {
        table: String,
        column: String,
    },
    RenameColumn {
        table: String,
        column: String,
        to: String,
    },
    /// What is `None` stays as it was.
    ChangeColumn {
        table: String,
        column: String,
        data_type: Option<String>,
        nullable: Option<bool>,
        /// `Some("")` takes the default away.
        default: Option<String>,
    },
    AddKey {
        table: String,
        key: Key,
    },
    /// A constraint or an index, by name.
    DropKey {
        /// Empty when the statement does not name it (`DROP INDEX x`).
        table: String,
        name: String,
    },
    CreateEnum {
        name: String,
        values: Vec<String>,
    },
    AddEnumValue {
        name: String,
        value: String,
    },
    DropEnum {
        name: String,
    },
    /// `column` is empty for a comment on the table.
    Comment {
        table: String,
        column: String,
        text: String,
    },
    /// Columns a class gives to every table class that names it in
    /// [`TableDef::includes`] (`@MappedSuperclass`, `gorm.Model`, an abstract
    /// base class). It is no table itself.
    Mixin {
        type_name: String,
        columns: Vec<ColumnDef>,
        keys: Vec<Key>,
        includes: Vec<String>,
        /// As [`TableDef::relations`], for a class whose table is named elsewhere.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        relations: Vec<Relation>,
    },
    /// What one class says about the table of another, or of the class it
    /// extends: the join column of a one-to-many relation, the fields of a
    /// subclass that has no table of its own. The table is found by the class,
    /// as [`Reference::by_type`] is.
    OfType {
        type_name: String,
        columns: Vec<ColumnDef>,
        keys: Vec<Key>,
    },
    /// A view: code reads it like a table, and it is none. `reads`: the tables and
    /// views its query names.
    View {
        name: String,
        reads: Vec<String>,
    },
    /// `CREATE EXTENSION vector WITH SCHEMA extensions`: the database has the
    /// extension from here on. `name` is the extension's own name as written,
    /// without quotes and without a schema: one database has an extension once,
    /// whatever schema it puts its types and functions in. That schema is
    /// `schema`, "" when none is written.
    CreateExtension {
        name: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        schema: String,
    },
    /// `DROP EXTENSION vector`.
    DropExtension {
        name: String,
    },
    /// A statement about a table that was seen but not understood. `table` is
    /// empty when not even that is known.
    Unread {
        table: String,
        why: String,
    },
}

impl Default for SchemaOp {
    fn default() -> Self {
        SchemaOp::Unread {
            table: String::new(),
            why: String::new(),
        }
    }
}

/// The schemas a database product uses when none is written.
const USUAL_SCHEMAS: [&str; 3] = ["public", "dbo", "main"];

/// What the name of a table or an enum is compared by: without case, without
/// quotes, and without a schema that means the same as none.
///
/// A graph name ([`is_graph_name`]) is compared as it is, without the space
/// around it and without backticks: labels and types have a case, and no
/// schema. A SQL name never compares like one: what would start with `:` gets
/// a quote in front.
pub fn compared(name: &str) -> String {
    if is_graph_name(name) {
        return without_backticks(name);
    }
    let plain: String = name.chars().filter(|c| !"\"`'[]".contains(*c)).collect();
    let lower = plain.trim().to_lowercase();
    let lower = match lower.starts_with(':') {
        true => format!("\"{lower}"),
        false => lower,
    };
    match lower.rsplit_once('.') {
        Some((before, table)) if USUAL_SCHEMAS.contains(&last_part(before)) => table.to_string(),
        _ => lower,
    }
}

/// A name without what stands in front of it. A graph name has nothing in front
/// of it, also when it holds a dot (`` :`com.shop.Order` ``).
pub fn last_part(name: &str) -> &str {
    if is_graph_name(name) {
        return name;
    }
    name.rsplit('.').next().unwrap_or(name)
}

/// The table that stands for the node label `name` of a graph database (Neo4j,
/// Memgraph, Kuzu, LadybugDB): `User` and `` `User` `` give `:User`, and
/// `` `My Label` `` gives `:My Label`. The case stays as it is written, since
/// labels are told apart by it. A name that has the colon already keeps it.
pub fn graph_label(name: &str) -> String {
    let bare = without_backticks(name);
    format!(":{}", bare.strip_prefix(':').unwrap_or(&bare))
}

/// The table that stands for the relationship type `name` of a graph database:
/// `FOLLOWS` gives `[:FOLLOWS]`. As [`graph_label`], and a name that is written
/// as `:FOLLOWS` or `[:FOLLOWS]` already gives the same.
pub fn graph_relation(name: &str) -> String {
    let bare = without_backticks(name);
    let inner = bare.strip_prefix("[:").and_then(|b| b.strip_suffix(']'));
    let inner = inner.unwrap_or_else(|| bare.strip_prefix(':').unwrap_or(&bare));
    format!("[:{inner}]")
}

/// Whether a name is that of a node label (`:User`) or a relationship type
/// (`[:FOLLOWS]`), as [`graph_label`] and [`graph_relation`] make them.
pub fn is_graph_name(name: &str) -> bool {
    let mut chars = name.trim_start().chars().filter(|c| *c != '`');
    let first = chars.next();
    let second = chars.next();
    let is_word = |c: Option<char>| c.is_some_and(|c| !matches!(c, ':' | '[' | ']') && !c.is_whitespace());
    match (first, second) {
        (Some(':'), second) => is_word(second),
        (Some('['), Some(':')) => {
            let bare = without_backticks(name);
            bare.ends_with(']') && is_word(bare[2..].chars().next()) && bare.len() > 3
        }
        _ => false,
    }
}

/// Whether a name is that of a relationship type (`[:FOLLOWS]`).
pub fn is_graph_relation(name: &str) -> bool {
    is_graph_name(name) && name.trim_start().trim_start_matches('`').starts_with('[')
}

fn without_backticks(name: &str) -> String {
    let plain: String = name.chars().filter(|c| *c != '`').collect();
    plain.trim().to_string()
}

/// The key of a relationship type that says at which label it starts (`start`
/// true) or ends: `[:FOLLOWS]` from `:User` to `:User` has two. It is a foreign
/// key over no column, named `start :User` or `end :User`, so that a type that
/// joins several labels has one key for each, and the graph refers from the
/// type to the label. `label` is a graph name, or a bare one that
/// [`graph_label`] makes one of.
pub fn relation_end(start: bool, label: &str) -> Key {
    let label = match is_graph_name(label) {
        true => compared(label),
        false => graph_label(label),
    };
    let word = if start { "start" } else { "end" };
    Key {
        kind: KeyKind::Foreign,
        name: format!("{word} {label}"),
        to: Some(Reference {
            table: label,
            ..Reference::default()
        }),
        ..Key::default()
    }
}

/// Whether a key is one that [`relation_end`] makes, and which end: `Some(true)`
/// for the start.
pub fn relation_end_of(key: &Key) -> Option<bool> {
    let to = key.to.as_ref().filter(|to| !to.by_type && is_graph_name(&to.table))?;
    let is = |word: &str| key.name.strip_prefix(word).and_then(|rest| rest.strip_prefix(' '));
    let is_end = |rest: Option<&str>| rest.is_some_and(|rest| compared(rest) == compared(&to.table));
    match () {
        _ if key.kind != KeyKind::Foreign || !key.columns.is_empty() => None,
        _ if is_end(is("start")) => Some(true),
        _ if is_end(is("end")) => Some(false),
        _ => None,
    }
}

/// A table as one place defines it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TableDef {
    pub name: String,
    /// The class or struct behind it, "" for SQL. Other classes refer to it by
    /// this name ([`Reference::by_type`], `FactSite::target`).
    pub type_name: String,
    pub columns: Vec<ColumnDef>,
    pub keys: Vec<Key>,
    /// Classes whose columns it has too, as written (`BaseEntity`).
    pub includes: Vec<String>,
    /// `IF NOT EXISTS`: no second table, and no error, when it is there.
    pub if_missing: bool,
    pub comment: String,
    /// The fields of the class that lead to rows of other classes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relations: Vec<Relation>,
}

/// A field of a model class that leads to rows of another one: `Author User`,
/// `Items []Item`. A query follows it by its name (`Preload("Author")`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Relation {
    pub field: String,
    /// The other class, as written in the file of this one.
    pub class: String,
    /// The table between the two, "" without one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub through: String,
    /// True when the name of the table between is made by a rule.
    #[serde(default, skip_serializing_if = "is_false")]
    pub guessed: bool,
    /// Whether the table of this class has the key, and not the other one.
    #[serde(default, skip_serializing_if = "is_false")]
    pub holds_key: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ColumnDef {
    /// The column's name in the database. Made from a field's name when none is
    /// written; `certain` is then false.
    pub name: String,
    /// The field behind it, when it has another name.
    pub field: String,
    /// As written, one space between words (`varchar(255)`, `numeric(10, 2)`),
    /// or the type of the field (`String`, `uuid.UUID`).
    pub data_type: String,
    /// `None`: not said, and not certain from the rules of the language.
    pub nullable: Option<bool>,
    pub default: Option<String>,
    /// `serial`, `GENERATED ... AS IDENTITY`, `AUTO_INCREMENT`, `@GeneratedValue`.
    pub generated: bool,
    pub certain: bool,
    pub line: i64,
    /// Given by the resolver, for a column that another file adds than the one
    /// the table is created in. A reader leaves it empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    pub comment: String,
}

/// A key, constraint or index over columns. One written behind a column is
/// given here too, with that one column.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub kind: KeyKind,
    /// "" when none is written.
    pub name: String,
    /// In order. An expression stands as it is written.
    pub columns: Vec<String>,
    /// For [`KeyKind::Foreign`].
    pub to: Option<Reference>,
    /// The condition of a partial index or the text of a check, "" without one.
    pub condition: String,
    /// True when it may not be there, or not like this: a relation of a library
    /// that writes no key, a join column whose name follows from a rule.
    #[serde(default, skip_serializing_if = "is_false")]
    pub guessed: bool,
    /// 0 when the reader does not say; the line of its site is meant then.
    #[serde(default)]
    pub line: i64,
    /// Given by the resolver, as [`ColumnDef::file`] is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// How an index is kept, in small letters as written: `hnsw`, `ivfflat`,
    /// `gin`, `gist`, `brin`, `hash`, `btree`, and of a graph database `vector`,
    /// `fulltext`, `text`, `range`, `point`. "" when none is written.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    /// The operator class of each column, in the order of `columns`, "" for a
    /// column without one: `["vector_cosine_ops"]`. Empty when no column has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<String>,
    /// The settings of an index (`WITH (...)`, `OPTIONS {...}`), as `name =
    /// value` with ", " between: `m = 16, ef_construction = 64`, `dimensions =
    /// 1536, similarity = cosine`. "" when none are written.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub options: String,
}

fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyKind {
    Primary,
    Unique,
    Foreign,
    #[default]
    Index,
    Check,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    /// The table, or the class when `by_type`.
    pub table: String,
    pub by_type: bool,
    /// Empty: its primary key.
    pub columns: Vec<String>,
    /// `cascade`, `set null`, ... in lower case; "" when not said.
    pub on_delete: String,
}

// ---------------------------------------------------------------------------
// What the resolver makes of it
// ---------------------------------------------------------------------------

/// Every database of a repository after all its files have run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Schema {
    pub databases: Vec<Database>,
}

/// The tables one chain of migrations, one snapshot or the models of one
/// service describe together.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Database {
    /// The folder its files are in, relative to the repository: what tells two
    /// databases of one repository apart.
    pub name: String,
    pub source: SchemaSource,
    pub tables: Vec<Table>,
    pub enums: Vec<EnumDef>,
    /// What could not be read. Not empty: the tables are "as far as it could
    /// be read".
    pub unread: Vec<Place>,
    /// The extensions it has after all statements ran (`vector` of pgvector),
    /// in the order they were created.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<Extension>,
}

/// An extension of a database, and where it is created.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extension {
    /// As [`SchemaOp::CreateExtension`] has it.
    pub name: String,
    /// The schema of its types and functions, "" when none is written.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub schema: String,
    pub file: String,
    pub line: i64,
}

impl Database {
    /// What tells it from the other databases of the repository.
    pub fn id(&self) -> String {
        let source = match self.source {
            SchemaSource::Migration => "migrations",
            SchemaSource::Snapshot => "snapshot",
            SchemaSource::Model => "models",
        };
        format!("{source}:{}", self.name)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub keys: Vec<Key>,
    pub comment: String,
    /// Where it is created.
    pub place: Place,
    /// Where it was changed afterwards, in the order of the changes.
    pub changes: Vec<Place>,
    /// The classes that stand for it in code, with their places.
    pub models: Vec<Place>,
    pub certain: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnumDef {
    pub name: String,
    pub values: Vec<String>,
    pub place: Place,
}

/// A name that is no table of the databases although a file says something about it:
/// what the code means that uses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoTable {
    pub name: String,
    pub why: WhyNoTable,
    pub place: Place,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhyNoTable {
    /// A view over these tables.
    View { reads: Vec<String> },
    /// The table got this name.
    Renamed { to: String },
    /// The table was dropped.
    Dropped,
    /// Only a test, an example or a file that is kept and not run creates it.
    Aside,
}

/// A place in a file, and what is there: the name of a class, the reason why
/// something could not be read, or "".
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Place {
    pub file: String,
    pub line: i64,
    pub what: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_compared_without_case_quotes_and_the_usual_schema() {
        assert_eq!(compared("Public.Users"), "users");
        assert_eq!(compared("shop.dbo.Orders"), "orders");
        assert_eq!(compared("[dbo].[Orders]"), "orders");
        assert_eq!(compared(" main.`orders` "), "orders");
        assert_eq!(compared("\"auth\".\"Users\""), "auth.users");
        assert_eq!(compared("public"), "public");
        assert_eq!(last_part("a.b.c"), "c");
    }

    #[test]
    fn graph_names_keep_their_case_and_meet_no_sql_name() {
        assert_eq!(graph_label("User"), ":User");
        assert_eq!(graph_label(" `My Label` "), ":My Label");
        assert_eq!(graph_label(":User"), ":User");
        assert_eq!(graph_relation("FOLLOWS"), "[:FOLLOWS]");
        assert_eq!(graph_relation("`ACTED IN`"), "[:ACTED IN]");
        assert_eq!(graph_relation("[:FOLLOWS]"), "[:FOLLOWS]");
        assert_eq!(graph_relation(":FOLLOWS"), "[:FOLLOWS]");

        for name in [
            ":User",
            " :User ",
            ":`My Label`",
            "`:Person`",
            "[:FOLLOWS]",
            "[`:ACTED IN`]",
            ":a.b",
        ] {
            assert!(is_graph_name(name), "{name}");
        }
        for name in [
            "users",
            "[dbo].[Orders]",
            ":",
            "[:]",
            "[: x]",
            ":`",
            "",
            "::x",
            "\":User\"",
            "a:b",
        ] {
            assert!(!is_graph_name(name), "{name}");
        }
        assert!(is_graph_relation("[:FOLLOWS]") && !is_graph_relation(":FOLLOWS"));

        assert_eq!(compared(" :User "), ":User");
        assert_eq!(compared(":`My Label`"), ":My Label");
        assert_eq!(compared("[:FOLLOWS]"), "[:FOLLOWS]");
        assert_ne!(compared(":User"), compared(":user"));
        assert_ne!(compared("[:FOLLOWS]"), compared(":FOLLOWS"));
        // A quoted SQL name that looks like one is no graph name.
        assert_eq!(compared("\":user\""), "\":user");
        assert_ne!(compared("\":user\""), compared(":user"));
        assert_ne!(compared("[:follows]"), compared("\"[:follows]\""));
        for sql in ["user", "users", "User", "public.user", "\"User\""] {
            assert_ne!(compared(sql), compared(":User"), "{sql}");
            assert_ne!(compared(sql), compared(":user"), "{sql}");
        }
        assert_eq!(last_part(":com.shop.Order"), ":com.shop.Order");
        assert_eq!(last_part("[:a.B]"), "[:a.B]");
    }

    #[test]
    fn the_ends_of_a_relationship_type_are_keys_to_labels() {
        let start = relation_end(true, "User");
        assert_eq!(start.kind, KeyKind::Foreign);
        assert_eq!(start.name, "start :User");
        assert!(start.columns.is_empty());
        assert_eq!(start.to.as_ref().map(|to| to.table.as_str()), Some(":User"));
        assert_eq!(relation_end_of(&start), Some(true));
        assert_eq!(relation_end_of(&relation_end(false, ":`Movie`")), Some(false));
        let other = Key {
            columns: vec!["owner_id".into()],
            ..relation_end(true, ":User")
        };
        assert_eq!(relation_end_of(&other), None);
        assert_eq!(relation_end_of(&Key::default()), None);
    }

    /// What older versions stored reads back the same, and is written the same.
    #[test]
    fn new_fields_are_left_out_while_they_are_empty() {
        let key = Key {
            columns: vec!["a".into()],
            ..Key::default()
        };
        let text = serde_json::to_string(&key).unwrap();
        assert!(!text.contains("method") && !text.contains("ops") && !text.contains("options"));
        assert_eq!(serde_json::from_str::<Key>(&text).unwrap(), key);
        let database = Database::default();
        let text = serde_json::to_string(&database).unwrap();
        assert!(!text.contains("extensions"));
        let op = SchemaOp::CreateExtension {
            name: "vector".into(),
            schema: String::new(),
        };
        let text = serde_json::to_string(&op).unwrap();
        assert_eq!(text, r#"{"op":"create_extension","name":"vector"}"#);
        assert_eq!(serde_json::from_str::<SchemaOp>(&text).unwrap(), op);
    }
}
