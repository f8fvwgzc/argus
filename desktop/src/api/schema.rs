//! Wire types of `POST schema` (DESIGN.md section 13): the databases the files of a folder describe, and
//! the code that uses their tables. Tolerant like [`super::models`]: a table or column that does not say it
//! is certain is read as not certain.

use serde_json::{Value, json};

use super::models::wire;

wire! {
    /// The answer: the databases, or `why` and `reason` when there is nothing to read them from.
    pub struct Known {
        pub databases: Vec<Database>,
        pub uses: Vec<Use>,
        /// False: files have changed since they were read.
        pub fresh: bool,
        /// `"unknown_folder" | "gone" | "indexing" | "busy" | "failed"`.
        pub why: Option<String>,
        pub reason: String,
    }

    /// The tables one chain of migrations, one schema file or the classes of one service describe together.
    pub struct Database {
        /// The folder its files are in; `""` is the project itself.
        pub name: String,
        /// `"migration" | "snapshot" | "model"`.
        pub source: String,
        pub tables: Vec<Table>,
        pub enums: Vec<EnumDef>,
        /// What could not be read.
        pub unread: Vec<Place>,
    }

    pub struct Table {
        pub name: String,
        pub columns: Vec<Column>,
        pub keys: Vec<Key>,
        pub comment: String,
        /// Where it is created.
        pub place: Place,
        /// Where it was changed afterwards, in order.
        pub changes: Vec<Place>,
        /// The classes that stand for it in code.
        pub models: Vec<Place>,
        pub certain: bool,
    }

    pub struct Column {
        pub name: String,
        /// The field behind it, when it has another name.
        pub field: String,
        pub data_type: String,
        /// `None`: the files do not say.
        pub nullable: Option<bool>,
        pub default: Option<String>,
        pub generated: bool,
        pub certain: bool,
        pub line: i64,
        /// Only when another file adds it than the one that creates the table.
        pub file: String,
        pub comment: String,
    }

    pub struct Key {
        /// `"primary" | "unique" | "foreign" | "index" | "check"`.
        pub kind: String,
        pub name: String,
        pub columns: Vec<String>,
        pub to: Option<Reference>,
        pub condition: String,
        pub guessed: bool,
        pub line: i64,
        pub file: String,
    }

    pub struct Reference {
        /// The table, or the class when `by_type`.
        pub table: String,
        pub by_type: bool,
        /// Empty: its primary key.
        pub columns: Vec<String>,
        pub on_delete: String,
    }

    pub struct EnumDef {
        pub name: String,
        pub values: Vec<String>,
        pub place: Place,
    }

    /// A place in a file, and what is there.
    pub struct Place {
        pub file: String,
        pub line: i64,
        pub what: String,
    }

    /// A function or class that reads or writes a table.
    pub struct Use {
        pub table: String,
        /// [`Database::id`]; `""` when the code does not say which one it means.
        pub database: String,
        pub writes: bool,
        pub test: bool,
        pub guessed: bool,
        pub file: String,
        pub line: i64,
        pub by: String,
    }
}

/// `schema`, a POST.
pub const SCHEMA: &str = "schema";

/// The body of `POST schema`.
pub fn body(folder: &str) -> Value {
    json!({ "repo": folder })
}

impl Database {
    /// What tells it from the others of the project, as [`Use::database`] names it.
    pub fn id(&self) -> String {
        let source = match self.source.as_str() {
            "snapshot" => "snapshot",
            "model" => "models",
            _ => "migrations",
        };
        format!("{source}:{}", self.name)
    }
}

/// The schemas a database product uses when none is written.
const USUAL_SCHEMAS: [&str; 3] = ["public", "dbo", "main"];

/// What names of tables are compared by, as the daemon does: without case and quotes, and without a schema
/// that means the same as none.
pub fn compared(name: &str) -> String {
    let plain: String = name.chars().filter(|c| !"\"`'[]".contains(*c)).collect();
    let lower = plain.trim().to_lowercase();
    match lower.rsplit_once('.') {
        Some((before, table)) if USUAL_SCHEMAS.contains(&last_part(before)) => table.to_string(),
        _ => lower,
    }
}

fn last_part(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// Whether `name` in code can mean `table`: a name without a schema is also that of a table in one.
pub fn can_mean(name: &str, table: &str) -> bool {
    let (wanted, table) = (compared(name), compared(table));
    table == wanted || !name.contains('.') && last_part(&table) == wanted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;

    #[test]
    fn an_answer_of_the_contract_is_read() {
        let known: Known = from_value(&json!({
            "ok": true, "fresh": true,
            "databases": [{"name": "db/migrations", "source": "migration", "enums": [], "unread": [], "tables": [{
                "name": "orders", "comment": "", "certain": true, "changes": [], "models": [],
                "place": {"file": "db/migrations/001.sql", "line": 3, "what": ""},
                "columns": [{"name": "id", "field": "", "data_type": "uuid", "nullable": false, "default": null,
                             "generated": false, "certain": true, "line": 4, "comment": ""}],
                "keys": [{"kind": "foreign", "name": "", "columns": ["customer_id"], "condition": "", "line": 5,
                          "to": {"table": "customers", "by_type": false, "columns": [], "on_delete": "cascade"}}]}]}],
            "uses": [{"table": "orders", "database": "migrations:db/migrations", "writes": true, "test": false,
                      "guessed": false, "file": "shop/orders.py", "line": 8, "by": "save"}]}));
        let database = &known.databases[0];
        assert_eq!((database.id(), known.why), ("migrations:db/migrations".into(), None));
        let table = &database.tables[0];
        assert!(table.certain && table.columns[0].nullable == Some(false) && !table.keys[0].guessed);
        assert_eq!(table.keys[0].to.as_ref().unwrap().on_delete, "cascade");
        assert!(known.uses[0].writes);
    }

    #[test]
    fn what_does_not_say_it_is_certain_is_not() {
        let table: Table = from_value(&json!({ "name": "orders", "columns": [{ "name": "id" }] }));
        assert!(!table.certain && !table.columns[0].certain);
        assert_eq!(table.columns[0].nullable, None);
        let known: Known = from_value(&json!({ "why": "busy", "reason": "The graph is being written." }));
        assert!(!known.fresh && known.why.as_deref() == Some("busy"));
    }

    #[test]
    fn names_are_compared_as_the_daemon_does() {
        assert_eq!(compared("Public.Users"), "users");
        assert_eq!(compared("shop.dbo.Orders"), "orders");
        assert_eq!(compared("\"auth\".\"Users\""), "auth.users");
        assert!(can_mean("users", "auth.users") && can_mean("Users", "public.users"));
        assert!(!can_mean("shop.users", "auth.users") && !can_mean("user", "users"));
    }
}
