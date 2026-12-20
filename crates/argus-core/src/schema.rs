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
pub fn compared(name: &str) -> String {
    let plain: String = name.chars().filter(|c| !"\"`'[]".contains(*c)).collect();
    let lower = plain.trim().to_lowercase();
    match lower.rsplit_once('.') {
        Some((before, table)) if USUAL_SCHEMAS.contains(&last_part(before)) => table.to_string(),
        _ => lower,
    }
}

/// A name without what stands in front of it.
pub fn last_part(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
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
}
