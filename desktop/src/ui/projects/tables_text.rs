//! What the Tables page says: which tables belong together, who uses them, and the words for both. Plain
//! functions over the answer of `POST schema`, no view. What is not certain is said in words, with the same
//! reasons as `argus schema`.

use std::collections::BTreeMap;

use gpui::SharedString;

use super::diagram_view::{Card, CardRow, Drawing, Tie};
use crate::api::schema::{Column, Database, Key, Known, Place, Table, Use, can_mean, compared};
use crate::ui::widgets;

/// A foreign key as a line between two tables of one database.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    /// The table with the key, and which of its keys it is.
    pub from: usize,
    pub key: usize,
    /// Nothing: no file that was read describes the table in this database.
    pub to: Option<usize>,
    /// Not declared, or only its class is known.
    pub guessed: bool,
}

/// The foreign keys of a database, in the order of its tables.
pub fn lines(database: &Database) -> Vec<Line> {
    let tables = &database.tables;
    let named = |name: &str| {
        let wanted = compared(name);
        tables.iter().position(|t| compared(&t.name) == wanted)
    };
    let of_class = |class: &str| {
        let mut tables = (0..tables.len()).filter(|ix| tables[*ix].models.iter().any(|m| m.what == class));
        let only = tables.next()?;
        tables.next().is_none().then_some(only)
    };
    let keys = tables
        .iter()
        .enumerate()
        .flat_map(|(from, t)| t.keys.iter().enumerate().map(move |(key, k)| (from, key, k)));
    keys.filter_map(|(from, key, k)| {
        let to = k.to.as_ref().filter(|_| k.kind == "foreign")?;
        Some(Line {
            from,
            key,
            to: if to.by_type {
                of_class(&to.table)
            } else {
                named(&to.table)
            },
            guessed: k.guessed || to.by_type,
        })
    })
    .collect()
}

/// Who reads or writes a table: the code before the tests, what is certain before what is not. The classes
/// that stand for the table are not counted as users.
pub fn users<'a>(known: &'a Known, database: &Database, table: &Table) -> Vec<&'a Use> {
    let (id, name) = (database.id(), compared(&table.name));
    let is_model = |u: &Use| table.models.iter().any(|m| m.what == u.by && m.file == u.file);
    let is_of = |u: &Use| match u.database.as_str() {
        "" => can_mean(&u.table, &table.name),
        of => of == id && compared(&u.table) == name,
    };
    let mut users: Vec<&Use> = known.uses.iter().filter(|u| is_of(u) && !is_model(u)).collect();
    users.sort_by_key(|u| (u.test, u.guessed || u.database.is_empty()));
    users
}

/// How many of them read (`writes` false) or write it: in the code, and in its tests.
pub fn user_counts(users: &[&Use], writes: bool) -> (usize, usize) {
    let of = |test| users.iter().filter(|u| u.writes == writes && u.test == test).count();
    (of(false), of(true))
}

/// Names that code uses as tables and no file describes, with the places that use them.
pub fn only_named(known: &Known) -> Vec<(&str, Vec<&Use>)> {
    let tables = || known.databases.iter().flat_map(|d| &d.tables);
    let mut named: BTreeMap<&str, Vec<&Use>> = BTreeMap::new();
    for u in &known.uses {
        if !tables().any(|t| can_mean(&u.table, &t.name)) {
            named.entry(&u.table).or_default().push(u);
        }
    }
    named.into_iter().collect()
}

/// A line of the list of tables.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableRow {
    pub name: SharedString,
    pub columns: usize,
    /// The tables it refers to.
    pub refers: SharedString,
    /// Functions and classes that read and that write it, without tests.
    pub read: usize,
    pub written: usize,
    pub certain: bool,
    pub place: SharedString,
}

/// Every table of a database, by name.
pub fn table_rows(known: &Known, database: &Database) -> Vec<TableRow> {
    let lines = lines(database);
    let mut rows: Vec<TableRow> = database
        .tables
        .iter()
        .enumerate()
        .map(|(ix, table)| {
            let users = users(known, database, table);
            let mut refers: Vec<&str> = Vec::new();
            for line in lines.iter().filter(|l| l.from == ix) {
                let name = target(database, line);
                if !refers.contains(&name) {
                    refers.push(name);
                }
            }
            TableRow {
                name: table.name.clone().into(),
                columns: table.columns.len(),
                refers: refers.join(", ").into(),
                read: user_counts(&users, false).0,
                written: user_counts(&users, true).0,
                certain: table.certain,
                place: spot(&table.place.file, table.place.line).into(),
            }
        })
        .collect();
    rows.sort_by_key(|row| compared(&row.name));
    rows
}

/// The name of the table a line goes to.
pub fn target<'a>(database: &'a Database, line: &Line) -> &'a str {
    let written = |key: &'a Key| key.to.as_ref().map_or("", |to| to.table.as_str());
    match line.to {
        Some(ix) => &database.tables[ix].name,
        None => written(&database.tables[line.from].keys[line.key]),
    }
}

/// `file:line`, without a line nobody knows.
pub fn spot(file: &str, line: i64) -> String {
    if line > 0 && !file.is_empty() {
        format!("{file}:{line}")
    } else {
        file.into()
    }
}

/// One fact, what is said about it, and where it stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub text: String,
    /// Quiet words after it.
    pub words: String,
    pub file: String,
    pub line: i64,
    /// The table it leads to.
    pub table: Option<String>,
}

/// A column, as its line shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColumnRow {
    pub name: SharedString,
    pub data_type: SharedString,
    pub null: SharedString,
    pub default: SharedString,
    pub key: SharedString,
    pub certain: bool,
    pub more: SharedString,
    /// The line, with its file where that is not the one of the table.
    pub line: SharedString,
    pub place: SharedString,
}

/// The columns of a table, with the keys each is a part of.
pub fn column_rows(database: &Database, table: usize) -> Vec<ColumnRow> {
    let lines = lines(database);
    let table_ix = table;
    let table = &database.tables[table];
    table
        .columns
        .iter()
        .map(|column| {
            let mut keys: Vec<String> = Vec::new();
            for (ix, key) in table.keys.iter().enumerate() {
                if !key.columns.iter().any(|c| compared(c) == compared(&column.name)) {
                    continue;
                }
                match key.kind.as_str() {
                    "primary" => keys.insert(0, "primary".into()),
                    "unique" => keys.push("unique".into()),
                    "foreign" => {
                        let line = lines.iter().find(|l| (l.from, l.key) == (table_ix, ix));
                        let unsure = if line.is_some_and(|l| l.guessed) {
                            " (guessed)"
                        } else {
                            ""
                        };
                        keys.extend(line.map(|l| format!("refers to {}{unsure}", target(database, l))));
                    }
                    _ => {}
                }
            }
            ColumnRow {
                name: column.name.clone().into(),
                data_type: or_words(&column.data_type, "not known").into(),
                null: null_words(column.nullable).into(),
                default: default_words(column).into(),
                key: keys.join(", ").into(),
                certain: column.certain,
                more: more_words(column).into(),
                line: line_of(column, table).into(),
                place: place_of(&column.file, column.line, table).into(),
            }
        })
        .collect()
}

fn or_words<'a>(text: &'a str, words: &'a str) -> &'a str {
    if text.trim().is_empty() { words } else { text }
}

pub fn null_words(nullable: Option<bool>) -> &'static str {
    match nullable {
        Some(false) => "Never",
        Some(true) => "Can be",
        None => "Not said",
    }
}

fn default_words(column: &Column) -> String {
    match column.default.as_deref().filter(|d| !d.is_empty()) {
        Some(default) => default.into(),
        None if column.generated => "generated".into(),
        None => String::new(),
    }
}

/// The field behind a column and its comment.
fn more_words(column: &Column) -> String {
    let mut words = Vec::new();
    if !column.field.is_empty() {
        words.push(format!("in code {}", column.field));
    }
    if column.generated && column.default.is_some() {
        words.push("generated".into());
    }
    if !column.comment.trim().is_empty() {
        words.push(column.comment.trim().into());
    }
    words.join(" · ")
}

/// A column or key stands in the file of its table, unless it says another.
fn place_of(file: &str, line: i64, table: &Table) -> String {
    match (file, line) {
        (_, ..=0) => String::new(),
        ("", line) => spot(&table.place.file, line),
        (file, line) => spot(file, line),
    }
}

fn line_of(column: &Column, table: &Table) -> String {
    if column.line > 0 && (column.file.is_empty() || column.file == table.place.file) {
        format!("line {}", column.line)
    } else {
        place_of(&column.file, column.line, table)
    }
}

pub fn certain_words(certain: bool) -> &'static str {
    if certain { "Certain" } else { "Not certain" }
}

/// Why something is not certain, for the pointer.
pub const NOT_CERTAIN: &str = "Not certain: it may not be there, or not like this. It comes from a statement that is \
                               only run sometimes, or that could not be read in full.";

/// The keys of a table: what they are, and what they say.
pub fn key_entries(database: &Database, table: usize) -> Vec<Entry> {
    let lines = lines(database);
    let of = &database.tables[table];
    of.keys
        .iter()
        .enumerate()
        .map(|(ix, key)| {
            let kind = match key.kind.as_str() {
                "primary" => "Primary key",
                "unique" => "Unique",
                "foreign" => "Foreign key",
                "index" => "Index",
                "check" => "Check",
                other => other,
            };
            let columns = key.columns.join(", ");
            let mut text = match columns.is_empty() {
                true => kind.to_string(),
                false => format!("{kind} on {columns}"),
            };
            let mut words: Vec<String> = Vec::new();
            let line = lines.iter().find(|l| (l.from, l.key) == (table, ix));
            if let (Some(to), Some(line)) = (&key.to, line) {
                text.push_str(&format!(" to {}", target(database, line)));
                if !to.columns.is_empty() {
                    text.push_str(&format!(" ({})", to.columns.join(", ")));
                }
                if !to.on_delete.is_empty() {
                    words.push(format!("on delete {}", to.on_delete));
                }
                words.extend(line_words(key, line).map(str::to_string));
            } else if key.guessed {
                words.push("not certain".into());
            }
            if !key.condition.is_empty() {
                words.push(key.condition.clone());
            }
            if !key.name.is_empty() {
                words.push(format!("named {}", key.name));
            }
            entry(text, words, &key.file, key.line, of).to(line.and_then(|l| l.to), database)
        })
        .collect()
}

/// What is not certain about a foreign key.
fn line_words(key: &Key, line: &Line) -> Option<&'static str> {
    let by_type = key.to.as_ref().is_some_and(|to| to.by_type);
    match line.to {
        Some(_) if by_type => Some("guessed: the table was found by the name of its class"),
        Some(_) if line.guessed => Some("guessed: no file declares it"),
        Some(_) => None,
        None if by_type => Some("not certain: the table of this class is not known"),
        None => Some("no file that was read describes this table in this database"),
    }
}

fn entry(text: String, words: Vec<String>, file: &str, line: i64, table: &Table) -> Entry {
    let at_table = file.is_empty() && line > 0;
    Entry {
        text,
        words: words.join(" · "),
        file: if at_table { &table.place.file } else { file }.into(),
        line,
        table: None,
    }
}

impl Entry {
    fn to(mut self, table: Option<usize>, database: &Database) -> Self {
        self.table = table.map(|ix| database.tables[ix].name.clone());
        self
    }
}

/// The tables with a foreign key to this one.
pub fn referring_entries(database: &Database, table: usize) -> Vec<Entry> {
    lines(database)
        .iter()
        .filter(|l| l.to == Some(table))
        .map(|line| {
            let from = &database.tables[line.from];
            let key = &from.keys[line.key];
            let text = match key.columns.join(", ") {
                columns if columns.is_empty() => from.name.clone(),
                columns => format!("{} by {columns}", from.name),
            };
            let words = line_words(key, line).map(str::to_string).into_iter().collect();
            entry(text, words, &key.file, key.line, from).to(Some(line.from), database)
        })
        .collect()
}

/// Who reads (`writes` false) or writes a table.
pub fn use_entries(users: &[&Use], writes: bool) -> Vec<Entry> {
    users
        .iter()
        .filter(|u| u.writes == writes)
        .map(|u| {
            let mut words = Vec::new();
            if u.test {
                words.push("in a test");
            }
            if u.guessed {
                words.push("not certain: matched by name only");
            } else if u.database.is_empty() {
                words.push("not certain: the code does not say in which database or schema");
            }
            Entry {
                text: or_words(&u.by, "code outside of a function").into(),
                words: words.join(" · "),
                file: u.file.clone(),
                line: u.line,
                table: None,
            }
        })
        .collect()
}

/// Places with what is there, or `none` where nothing is said.
pub fn place_entries(places: &[Place], none: &str) -> Vec<Entry> {
    places
        .iter()
        .map(|place| Entry {
            text: or_words(&place.what, none).into(),
            file: place.file.clone(),
            line: place.line,
            ..Entry::default()
        })
        .collect()
}

/// The lists of values that columns of the table have as their type.
pub fn type_entries(database: &Database, table: &Table) -> Vec<Entry> {
    let plain = |name: &str| compared(name.trim().trim_end_matches("[]"));
    let is_used = |name: &str| table.columns.iter().any(|c| plain(&c.data_type) == compared(name));
    let used = database.enums.iter().filter(|e| is_used(&e.name));
    used.map(|e| Entry {
        text: e.name.clone(),
        words: e.values.join(", "),
        file: e.place.file.clone(),
        line: e.place.line,
        table: None,
    })
    .collect()
}

/// The name of a database in a menu: its folder and what it was read from.
pub fn database_name(database: &Database) -> String {
    let folder = or_words(&database.name, "the project's folder");
    let source = match database.source.as_str() {
        "snapshot" => "schema file",
        "model" => "classes",
        _ => "migrations",
    };
    format!("{folder} · {source}")
}

/// Where the tables come from, and what that means for them.
pub fn source_words(source: &str) -> &'static str {
    match source {
        "snapshot" => "Read from a schema file.",
        "model" => "Read from classes: this is how the code sees the database. The database itself can be different.",
        _ => "Read from migrations, put together in their order. Argus does not look into the database itself.",
    }
}

/// Columns a table shows in the diagram: the one in the middle, and one beside it.
const MIDDLE_ROWS: usize = 14;
const SIDE_ROWS: usize = 6;

/// The diagram of a database: one table and its neighbours, or every table by its name.
pub fn drawing(database: &Database, middle: Option<usize>) -> Drawing {
    let mut ties = lines(database);
    ties.retain(|l| l.to.is_some() && middle.is_none_or(|m| l.from == m || l.to == Some(m)));
    let shown: Vec<usize> = (0..database.tables.len())
        .filter(|ix| match middle {
            None => true,
            Some(middle) => *ix == middle || ties.iter().any(|l| l.from == *ix || l.to == Some(*ix)),
        })
        .collect();
    let mut cards = Vec::new();
    // Where the columns of a key are in the rows of their table.
    let mut rows_of: Vec<Vec<&str>> = Vec::new();
    for &ix in &shown {
        let most = match middle {
            None => 0,
            Some(middle) if middle == ix => MIDDLE_ROWS,
            Some(_) => SIDE_ROWS,
        };
        let (card, columns) = card(database, ix, most, middle == Some(ix));
        cards.push(card);
        rows_of.push(columns);
    }
    let place = |table: usize| shown.iter().position(|ix| *ix == table);
    let ties = ties.iter().filter_map(|line| {
        let (from, to) = (place(line.from)?, place(line.to?)?);
        let first = database.tables[line.from].keys[line.key].columns.first();
        Some(Tie {
            from,
            row: first.and_then(|c| rows_of[from].iter().position(|shown| compared(shown) == compared(c))),
            to,
            guessed: line.guessed,
        })
    });
    Drawing {
        ties: ties.collect(),
        cards,
        middle: middle.and_then(place),
    }
}

/// A table with at most `most` of its columns: those with a key first, and only those unless `whole`.
fn card(database: &Database, table: usize, most: usize, whole: bool) -> (Card, Vec<&str>) {
    let of = &database.tables[table];
    let rows = column_rows(database, table);
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|ix| rows[*ix].key.is_empty());
    let keyed = rows.iter().filter(|r| !r.key.is_empty()).count();
    let wanted = if whole { rows.len() } else { keyed };
    // A row less for "and 4 more".
    let shown = if wanted > most { most.saturating_sub(1) } else { wanted };
    order.truncate(shown);
    order.sort_unstable();
    let columns = widgets::counted(of.columns.len() as i64, "column");
    let mut card = Card {
        name: of.name.clone().into(),
        words: if of.certain {
            columns
        } else {
            format!("{columns} · not certain")
        }
        .into(),
        ..Card::default()
    };
    if most == 0 {
        return (card, Vec::new());
    }
    for &ix in &order {
        let row = &rows[ix];
        let mut words = vec![row.data_type.to_string()];
        words.extend((!row.key.is_empty()).then(|| row.key.to_string()));
        words.extend((!row.certain).then(|| "not certain".into()));
        card.rows.push(CardRow {
            name: row.name.clone(),
            words: words.join(" · ").into(),
        });
        card.more.push(format!("{}  {}", row.name, words.join(" · ")).into());
    }
    let left = rows.len() - order.len();
    if left > 0 && !rows.is_empty() {
        card.rows.push(CardRow {
            name: "".into(),
            words: format!("and {}", widgets::counted(left as i64, "more column")).into(),
        });
    }
    (card, order.iter().map(|ix| of.columns[*ix].name.as_str()).collect())
}

/// The table the diagram opens with: the one with the most lines.
pub fn busiest(database: &Database) -> Option<usize> {
    let lines = lines(database);
    let count = |ix: &usize| lines.iter().filter(|l| l.from == *ix || l.to == Some(*ix)).count();
    (0..database.tables.len()).max_by_key(|ix| (count(ix), std::cmp::Reverse(*ix)))
}

/// How many places could not be read.
pub fn unread_words(places: usize) -> String {
    format!(
        "{} could not be read, so more can be there or be different.",
        widgets::counted(places as i64, "statement")
    )
}

pub const NO_USE: &str = "Nothing that was read uses it. A use can be missed: a statement that is put together while \
                          the program runs.";
pub const NO_TABLE: &str = "No file of this project describes a table. Argus reads migrations, schema files and \
                            classes that stand for tables. A database that is set up elsewhere is not seen.";
pub const ONLY_NAMED: &str = "Code uses these names as tables, and no file that was read describes them. A name that \
                              a query gives to a part of itself can be among them.";
pub const CHANGED: &str = "Files have changed since they were read. Argus reads them again by itself.";

#[cfg(test)]
pub mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::models::from_value;

    /// An invented shop: orders refer to customers, lines to orders, and a class to a class.
    pub fn shop() -> Known {
        from_value(&json!({
            "fresh": true,
            "databases": [{"name": "db/migrations", "source": "migration",
                "enums": [{"name": "order_state", "values": ["open", "paid"],
                           "place": {"file": "db/migrations/001.sql", "line": 1, "what": ""}}],
                "unread": [],
                "tables": [
                    {"name": "orders", "certain": true, "place": {"file": "db/migrations/001.sql", "line": 3},
                     "models": [{"file": "shop/models.py", "line": 4, "what": "Order"}],
                     "columns": [
                        {"name": "id", "data_type": "uuid", "nullable": false, "default": "new_id()", "certain": true, "line": 4},
                        {"name": "customer_id", "data_type": "uuid", "nullable": false, "certain": true, "line": 5},
                        {"name": "state", "data_type": "order_state", "certain": false, "line": 2,
                         "file": "db/migrations/002.sql", "field": "status"}],
                     "keys": [
                        {"kind": "primary", "columns": ["id"], "line": 4},
                        {"kind": "foreign", "columns": ["customer_id"], "line": 5,
                         "to": {"table": "public.customers", "columns": ["id"], "on_delete": "cascade"}},
                        {"kind": "foreign", "columns": ["shop_id"], "line": 6, "to": {"table": "shops"}}]},
                    {"name": "Customers", "certain": true, "place": {"file": "db/migrations/001.sql", "line": 9},
                     "columns": [{"name": "id", "data_type": "uuid", "certain": true, "line": 10}]},
                    {"name": "order_lines", "certain": false, "place": {"file": "db/migrations/003.sql", "line": 1},
                     "keys": [{"kind": "foreign", "columns": ["order_id"], "line": 2, "guessed": true,
                               "to": {"table": "orders"}},
                              {"kind": "foreign", "columns": [], "line": 3, "to": {"table": "Order", "by_type": true}}]}]}],
            "uses": [
                {"table": "orders", "database": "", "writes": false, "test": true, "file": "tests/orders.py", "line": 7, "by": "test_save"},
                {"table": "orders", "database": "", "writes": false, "file": "shop/report.py", "line": 8, "by": "totals"},
                {"table": "orders", "database": "migrations:db/migrations", "writes": true, "file": "shop/orders.py", "line": 12, "by": "save"},
                {"table": "orders", "database": "migrations:db/migrations", "writes": false, "file": "shop/models.py", "line": 4, "by": "Order"},
                {"table": "orders", "database": "models:shop", "writes": true, "file": "shop/other.py", "line": 1, "by": "other"},
                {"table": "recent", "database": "", "writes": false, "guessed": true, "file": "shop/report.py", "line": 20, "by": "newest"}]
        }))
    }

    #[test]
    fn a_foreign_key_leads_to_its_table_however_it_is_written() {
        let known = shop();
        let line = |from, key, to, guessed| Line { from, key, to, guessed };
        assert_eq!(
            lines(&known.databases[0]),
            [
                line(0, 1, Some(1), false),
                line(0, 2, None, false),
                line(2, 0, Some(0), true),
                // Only its class is known: found by that name, so guessed.
                line(2, 1, Some(0), true),
            ]
        );
    }

    #[test]
    fn a_table_is_used_by_code_before_tests_and_not_by_its_own_class() {
        let known = shop();
        let database = &known.databases[0];
        let by = |users: &[&Use]| users.iter().map(|u| u.by.clone()).collect::<Vec<_>>();
        let users = users(&known, database, &database.tables[0]);
        assert_eq!(by(&users), ["save", "totals", "test_save"]);
        let read = use_entries(&users, false);
        assert_eq!(
            read.iter().map(|e| e.words.as_str()).collect::<Vec<_>>(),
            [
                "not certain: the code does not say in which database or schema",
                "in a test · not certain: the code does not say in which database or schema"
            ]
        );
        assert_eq!(use_entries(&users, true)[0].words, "");
        assert_eq!(
            (user_counts(&users, false), user_counts(&users, true)),
            ((1, 1), (1, 0))
        );
        let named = only_named(&known);
        assert_eq!(
            (named.len(), named[0].0, by(&named[0].1)),
            (1, "recent", vec!["newest".into()])
        );
    }

    #[test]
    fn the_list_names_what_a_table_refers_to_and_counts_who_uses_it() {
        let known = shop();
        let rows = table_rows(&known, &known.databases[0]);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_ref()).collect();
        assert_eq!(names, ["Customers", "order_lines", "orders"]);
        let orders = &rows[2];
        assert_eq!(
            (
                orders.refers.as_ref(),
                orders.read,
                orders.written,
                orders.place.as_ref()
            ),
            ("Customers, shops", 1, 1, "db/migrations/001.sql:3")
        );
        // Both of its keys lead to the same table.
        assert_eq!((rows[1].refers.as_ref(), rows[1].certain), ("orders", false));
    }

    #[test]
    fn a_column_says_its_key_and_what_is_not_known() {
        let known = shop();
        let rows = column_rows(&known.databases[0], 0);
        let row = |ix: usize| {
            let r: &ColumnRow = &rows[ix];
            [&r.data_type, &r.null, &r.default, &r.key, &r.more, &r.place].map(|s| s.to_string())
        };
        assert_eq!(
            row(0),
            ["uuid", "Never", "new_id()", "primary", "", "db/migrations/001.sql:4"]
        );
        assert_eq!(row(1)[3], "refers to Customers");
        assert_eq!(
            row(2),
            [
                "order_state",
                "Not said",
                "",
                "",
                "in code status",
                "db/migrations/002.sql:2"
            ]
        );
        assert_eq!((rows[1].certain, rows[2].certain), (true, false));
        assert_eq!(
            (rows[0].line.as_ref(), rows[2].line.as_ref()),
            ("line 4", "db/migrations/002.sql:2")
        );
    }

    #[test]
    fn what_is_guessed_is_said_in_words() {
        let known = shop();
        let database = &known.databases[0];
        let keys = key_entries(database, 0);
        assert_eq!(keys[0].text, "Primary key on id");
        assert_eq!(keys[1].text, "Foreign key on customer_id to Customers (id)");
        assert_eq!(
            (keys[1].words.as_str(), keys[1].table.as_deref()),
            ("on delete cascade", Some("Customers"))
        );
        assert_eq!(
            (keys[2].words.as_str(), keys[2].table.as_deref()),
            ("no file that was read describes this table in this database", None)
        );
        let referring = referring_entries(database, 0);
        assert_eq!(
            referring
                .iter()
                .map(|e| (e.text.as_str(), e.words.as_str()))
                .collect::<Vec<_>>(),
            [
                ("order_lines by order_id", "guessed: no file declares it"),
                ("order_lines", "guessed: the table was found by the name of its class"),
            ]
        );
        assert_eq!(referring[0].file, "db/migrations/003.sql");
        assert_eq!(type_entries(database, &database.tables[0])[0].words, "open, paid");
        assert!(type_entries(database, &database.tables[1]).is_empty());
    }

    #[test]
    fn the_diagram_shows_a_table_with_its_neighbours_or_every_table() {
        let known = shop();
        let database = &known.databases[0];
        assert_eq!(busiest(database), Some(0));
        let one = drawing(database, Some(0));
        let names = |d: &Drawing| d.cards.iter().map(|c| c.name.to_string()).collect::<Vec<_>>();
        assert_eq!(names(&one), ["orders", "Customers", "order_lines"]);
        let tie = |from, row, to, guessed| Tie { from, row, to, guessed };
        assert_eq!(
            one.ties,
            [
                // From the row of customer_id; the key to a table nobody describes has no line.
                tie(0, Some(1), 1, false),
                tie(2, None, 0, true),
                tie(2, None, 0, true),
            ]
        );
        let words: Vec<&str> = one.cards[0].rows.iter().map(|r| r.words.as_ref()).collect();
        assert_eq!(
            words,
            [
                "uuid · primary",
                "uuid · refers to Customers",
                "order_state · not certain"
            ]
        );
        assert_eq!(one.cards[2].words, "0 columns · not certain");
        // The neighbour shows only columns with a key, and says that there are more.
        assert_eq!(one.cards[1].rows[0].words, "and 1 more column");
        let all = drawing(database, None);
        assert_eq!((all.cards.len(), all.ties.len(), all.middle), (3, 3, None));
        assert!(all.cards.iter().all(|c| c.rows.is_empty()));
        // A table without a relation stands alone.
        assert_eq!(names(&drawing(database, Some(1))), ["orders", "Customers"]);
        assert_eq!(busiest(&Database::default()), None);
    }

    #[test]
    fn a_wide_table_shows_its_keys_and_how_many_columns_are_left() {
        let columns: Vec<_> = (0..20)
            .map(|ix| json!({"name": format!("c{ix}"), "certain": true}))
            .collect();
        let database: Database = from_value(&json!({"tables": [{"name": "wide", "certain": true, "columns": columns,
            "keys": [{"kind": "primary", "columns": ["c19"], "line": 1}]}]}));
        let one = drawing(&database, Some(0));
        let rows = &one.cards[0].rows;
        assert_eq!((rows.len(), rows[0].name.as_ref()), (MIDDLE_ROWS, "c0"));
        assert_eq!(
            (rows[12].name.as_ref(), rows[13].words.as_ref()),
            ("c19", "and 7 more columns")
        );
    }

    #[test]
    fn a_database_is_named_by_its_folder_and_what_it_was_read_from() {
        let database = |name: &str, source: &str| Database {
            name: name.into(),
            source: source.into(),
            ..Database::default()
        };
        assert_eq!(database_name(&database("db", "snapshot")), "db · schema file");
        assert_eq!(database_name(&database("", "model")), "the project's folder · classes");
        assert!(source_words("model").contains("can be different"));
        assert_eq!(
            unread_words(1),
            "1 statement could not be read, so more can be there or be different."
        );
        assert_eq!(
            (spot("a.sql", 0), spot("a.sql", 4), spot("", 4)),
            ("a.sql".into(), "a.sql:4".into(), "".into())
        );
    }
}
