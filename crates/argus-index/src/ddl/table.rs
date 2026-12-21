//! `CREATE TABLE`: its columns, keys and where else they come from.

use super::control::{BEFORE_OBJECT, OBJECTS};
use super::cursor::{can_be_name, split, written, Cursor, Name};
use super::lex::{Kind, Token};
use super::Reader;
use crate::facts::sql_tables;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, TableDef};

pub(super) const AT_RUN_TIME: &str = "a part of it is made at run time";
pub(super) const NO_NAME: &str = "the name of the table is made at run time";

/// Types that nobody writes for SQLite. They are not looked for in the text: a
/// column can be called `number`.
const NOT_SQLITE: &[&str] = &[
    "bigserial",
    "bytea",
    "citext",
    "datetime2",
    "inet",
    "jsonb",
    "longtext",
    "mediumtext",
    "number",
    "nvarchar2",
    "serial",
    "smallserial",
    "timestamptz",
    "tsvector",
    "uniqueidentifier",
    "varchar2",
];

/// What can stand behind the columns of a table.
const TABLE_OPTIONS: &[&str] = &[
    "AS",
    "AUTO_INCREMENT",
    "BEGIN",
    "CACHE",
    "CHARACTER",
    "CHARSET",
    "CLUSTER",
    "COLLATE",
    "COMMENT",
    "COMPRESS",
    "DEFAULT",
    "DISTKEY",
    "DISTRIBUTED",
    "DISTSTYLE",
    "ELSE",
    "END",
    "ENGINE",
    "EXCEPTION",
    "IGNORE",
    "INHERITS",
    "LOCATION",
    "LOGGING",
    "NOCACHE",
    "NOCOMPRESS",
    "NOLOGGING",
    "NOPARALLEL",
    "ON",
    "OPTIONS",
    "ORDER",
    "ORGANIZATION",
    "PARALLEL",
    "PARTITION",
    "PCTFREE",
    "PRIMARY",
    "REPLACE",
    "ROW",
    "ROW_FORMAT",
    "SEGMENT",
    "SELECT",
    "SERVER",
    "SORTKEY",
    "STORAGE",
    "STRICT",
    "TABLESPACE",
    "TEXTIMAGE_ON",
    "USING",
    "WITH",
    "WITHOUT",
];

/// One entry between the parentheses of a table.
#[derive(Default)]
pub(super) struct Entry {
    pub column: Option<ColumnDef>,
    pub keys: Vec<Key>,
    /// The table it is `LIKE`.
    pub like: Option<String>,
    /// It takes over the keys and checks of that table too.
    with_keys: bool,
    /// A known type or an option of SQL stands in it: no sentence.
    pub is_sql: bool,
    /// A word that no database has there.
    pub strange: bool,
    pub hole: bool,
    /// It has something that SQLite does not have.
    pub not_sqlite: bool,
}

/// How a statement is written, which tells SQL from a sentence in a program.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Style {
    Upper,
    Lower,
    /// `Create table`
    Sentence,
}

impl Style {
    pub fn of(c: &Cursor) -> Style {
        let word = c.toks.first().map_or("", |t| t.text);
        if word.chars().all(char::is_uppercase) {
            Style::Upper
        } else if word.chars().all(char::is_lowercase) {
            Style::Lower
        } else {
            Style::Sentence
        }
    }
}

pub(super) fn unread(table: &str, why: impl Into<String>) -> SchemaOp {
    SchemaOp::Unread {
        table: table.to_string(),
        why: why.into(),
    }
}

/// First and last line of some tokens.
pub(super) fn lines(sql: &str, toks: &[Token]) -> (i64, i64) {
    match (toks.first(), toks.last()) {
        (Some(first), Some(last)) => (
            first.line,
            last.line + super::lex::count_lines(&sql[last.start..last.end]),
        ),
        _ => (0, 0),
    }
}

/// The columns of a key: plain names, or an expression as it is written. How
/// they are sorted and compared is left out.
pub(super) fn key_columns(c: &Cursor, toks: &[Token]) -> Vec<String> {
    split(toks)
        .into_iter()
        .map(|part| {
            let mut item = c.over(part);
            if let Some(name) = item.short_name().filter(|n| !n.text.is_empty()) {
                // MySQL: the first characters of a text, `name(10)`.
                let mut sized = item;
                if sized
                    .paren()
                    .is_some_and(|inner| inner.len() == 1 && inner[0].kind == Kind::Number)
                {
                    item = sized;
                }
                let sorted = item.rest().iter().enumerate().all(|(i, t)| match t.kind {
                    // `b COLLATE "C"`, `b text_pattern_ops DESC`
                    Kind::Word | Kind::Name => true,
                    // `v vector_ops(lists = 10)`, `pg_catalog."C"`
                    _ => i > 0,
                });
                if sorted {
                    return name.text;
                }
            }
            // `lower(name) gin_trgm_ops`: the operator class is no part of it.
            let part = &part[..ops_at(c, part).map_or(part.len(), |at| at.start)];
            let sorted = part
                .iter()
                .rposition(|t| !t.is_any(&["ASC", "DESC", "NULLS", "FIRST", "LAST"]))
                .map_or(0, |i| i + 1);
            written(c.sql, &part[..sorted])
        })
        .filter(|column| !column.is_empty())
        .collect()
}

/// Where the operator class of one column of an index stands, behind the column
/// or the expression: `d text_pattern_ops DESC`, `lower(c) gin_trgm_ops`,
/// `v vector_ops (lists = 10)` of PostgreSQL 13. `None` without one.
pub(super) fn ops_at(c: &Cursor, part: &[Token]) -> Option<std::ops::Range<usize>> {
    let mut item = c.over(part);
    if item.paren().is_none() {
        // A name, perhaps with its table or schema, and the arguments of a function.
        item.name();
        item.paren();
    }
    while !item.done() {
        if item.eat("COLLATE") {
            item.name();
        } else if item.is_any(&["ASC", "DESC", "NULLS", "FIRST", "LAST"]) {
            item.at += 1;
        } else if item.peek(0).is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Name)) {
            let from = item.at;
            item.name();
            item.paren();
            return (item.at > from).then_some(from..item.at);
        } else {
            return None;
        }
    }
    None
}

/// `REFERENCES table (columns) ON DELETE ...`, behind the first word.
fn reference(c: &mut Cursor) -> Option<Reference> {
    let table = c.name()?;
    let columns = c.paren().map(|inner| key_columns(c, inner)).unwrap_or_default();
    let mut on_delete = String::new();
    loop {
        if c.eat("ON DELETE") {
            on_delete = action(c);
        } else if c.eat("ON UPDATE") {
            action(c);
        } else if c.eat("MATCH") {
            c.at += 1;
        } else {
            break;
        }
    }
    Some(Reference {
        table: table.text,
        by_type: false,
        columns,
        on_delete,
    })
}

fn action(c: &mut Cursor) -> String {
    for (words, name) in [
        ("SET NULL", "set null"),
        ("SET DEFAULT", "set default"),
        ("NO ACTION", "no action"),
        ("CASCADE", "cascade"),
        ("RESTRICT", "restrict"),
    ] {
        if c.eat(words) {
            // PostgreSQL 15: `SET NULL (column)`.
            c.paren();
            return name.to_string();
        }
    }
    String::new()
}

/// Whether a key or constraint over the table starts here, and not a column
/// that is called `key` or `check`.
pub(super) fn starts_key(c: &Cursor) -> bool {
    let Some(first) = c.peek(0) else { return false };
    let next = |i: usize| c.peek(i);
    let opens = |i: usize| next(i).is_some_and(|t| t.is_sign("("));
    if first.is("CONSTRAINT") {
        return true;
    }
    if first.is_any(&["PRIMARY", "FOREIGN"]) {
        return next(1).is_some_and(|t| t.is("KEY"));
    }
    if first.is("CHECK") {
        return opens(1);
    }
    if first.is("EXCLUDE") {
        return opens(1) || next(1).is_some_and(|t| t.is("USING"));
    }
    if first.is("UNIQUE") {
        return true;
    }
    if !first.is_any(&["KEY", "INDEX", "FULLTEXT", "SPATIAL"]) {
        return false;
    }
    if next(1).is_some_and(|t| t.is_any(&["KEY", "INDEX"])) {
        return true;
    }
    // `KEY (a)`, `KEY name (a)`, `KEY name USING BTREE (a)`; `key varchar(20)`.
    let names =
        |i: usize| opens(i) && next(i + 1).is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Name) || t.is_sign("("));
    names(1)
        || next(2).is_some_and(|t| t.is_any(&["USING", "CLUSTERED", "NONCLUSTERED", "UNIQUE"]))
        || names(2) && !(c.knows_type(1) && next(1).is_some_and(|t| t.kind == Kind::Word))
}

/// A key or constraint over the table. `None` when it is none a schema needs.
pub(super) fn table_key(c: &mut Cursor) -> Option<Key> {
    let mut key = Key {
        line: c.peek(0)?.line,
        ..Key::default()
    };
    if c.eat("CONSTRAINT") && !c.is_any(&["PRIMARY", "UNIQUE", "FOREIGN", "CHECK"]) {
        key.name = c.short_name()?.text;
    }
    let from = c.at;
    if c.eat("PRIMARY KEY") {
        key.kind = KeyKind::Primary;
    } else if c.eat("UNIQUE") {
        key.kind = KeyKind::Unique;
        c.eat_any(&["KEY", "INDEX"]);
    } else if c.eat("FOREIGN KEY") {
        key.kind = KeyKind::Foreign;
    } else if c.eat("CHECK") {
        c.eat("NOT FOR REPLICATION");
        key.kind = KeyKind::Check;
        key.condition = written(c.sql, c.paren()?);
        return Some(key);
    } else if c.eat("EXCLUDE") {
        // The model has no kind for it; its text says what it is.
        while !c.done() && !c.is_sign("(") {
            c.at += 1;
        }
        c.paren()?;
        key.kind = KeyKind::Check;
        key.condition = written(c.sql, &c.toks[from..c.at]);
        return Some(key);
    } else if c.is_any(&["KEY", "INDEX", "FULLTEXT", "SPATIAL"]) {
        c.eat_any(&["KEY", "INDEX", "FULLTEXT", "SPATIAL"]);
    } else {
        return None;
    }
    c.eat("IF NOT EXISTS");
    // MySQL names the key here.
    let named = !c.is_any(&["CLUSTERED", "NONCLUSTERED", "NULLS", "USING"]);
    if named && key.kind != KeyKind::Primary {
        if let Some(name) = c.short_name() {
            key.name = name.text;
        }
    }
    while !c.done() && !c.is_sign("(") {
        // `PRIMARY KEY USING INDEX name` takes its columns from the index.
        c.at += 1;
    }
    let inner = c.paren()?;
    key.columns = key_columns(c, inner);
    // Cassandra: `PRIMARY KEY ((a, b), c)`.
    if let (KeyKind::Primary, Some(nested)) = (key.kind, c.over(inner).paren()) {
        let rest = inner.get(nested.len() + 3..).unwrap_or_default();
        key.columns = key_columns(c, nested);
        key.columns.extend(key_columns(c, rest));
    }
    if key.kind == KeyKind::Foreign {
        if !c.eat("REFERENCES") {
            return None;
        }
        key.to = Some(reference(c)?);
    }
    Some(key)
}

/// A column with its type and options; `None` when no name stands here.
pub(super) fn column(c: &mut Cursor) -> Option<Entry> {
    let first = c.peek(0)?;
    let name = match first.kind {
        // SQLite takes a name in single quotes.
        Kind::Text if c.knows_type(1) => Name {
            text: c.text()?,
            certain: true,
            quoted: true,
        },
        _ => c.short_name()?,
    };
    let mut entry = Entry::default();
    if name.text.is_empty() {
        entry.hole = true;
        return Some(entry);
    }
    if !can_be_name(&name) {
        return None;
    }
    let data_type = c.data_type();
    entry.is_sql = data_type.known;
    let mut def = ColumnDef {
        name: name.text,
        data_type: data_type.text,
        certain: name.certain && data_type.certain,
        line: first.line,
        ..ColumnDef::default()
    };
    options(c, &mut def, &mut entry);
    if !data_type.certain {
        def.nullable = None;
    }
    entry.column = Some(def);
    Some(entry)
}

/// What stands behind the type of a column.
fn options(c: &mut Cursor, def: &mut ColumnDef, entry: &mut Entry) {
    let mut key_name = String::new();
    let lower = def.data_type.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "serial" | "bigserial" | "smallserial" | "serial2" | "serial4" | "serial8"
    ) {
        def.generated = true;
        def.nullable = Some(false);
    }
    let (mut primary, mut open) = (false, false);
    while let Some(tok) = c.peek(0) {
        let from = c.at;
        let key = |kind: KeyKind, name: &mut String| Key {
            kind,
            name: std::mem::take(name),
            columns: vec![def.name.clone()],
            line: tok.line,
            ..Key::default()
        };
        if c.eat("CONSTRAINT") {
            key_name = c.short_name().map(|n| n.text).unwrap_or_default();
            continue;
        }
        if c.eat("NOT NULL") {
            def.nullable = Some(false);
        } else if c.eat("NULL") {
            def.nullable = def.nullable.or(Some(true));
        } else if c.eat("PRIMARY KEY") {
            entry.keys.push(key(KeyKind::Primary, &mut key_name));
            primary = true;
        } else if c.eat("UNIQUE") {
            entry.keys.push(key(KeyKind::Unique, &mut key_name));
            c.eat_any(&["KEY", "INDEX"]);
        } else if c.eat("CHECK") {
            let mut check = key(KeyKind::Check, &mut key_name);
            check.condition = c.paren().map(|inner| written(c.sql, inner)).unwrap_or_default();
            entry.keys.push(check);
        } else if c.eat("REFERENCES") {
            let mut foreign = key(KeyKind::Foreign, &mut key_name);
            foreign.to = reference(c);
            if foreign.to.as_ref().is_some_and(|to| !to.table.is_empty()) {
                entry.keys.push(foreign);
            } else {
                entry.hole = true;
            }
        } else if c.eat("DEFAULT") {
            c.eat("ON NULL");
            let text = c.expression();
            def.default = (!text.eq_ignore_ascii_case("null") && !text.is_empty()).then_some(text);
        } else if c.eat("GENERATED") {
            c.eat_any(&["ALWAYS", "BY"]);
            c.eat("DEFAULT");
            c.eat("ON NULL");
            c.eat("AS");
            if c.eat("IDENTITY") {
                def.nullable = Some(false);
                entry.not_sqlite = true;
            } else if c.eat("ROW") {
                // SQL Server's `AS ROW START`, `AS ROW END`.
                c.at += 1;
            }
            c.paren();
            def.generated = true;
        } else if c.eat("AS") {
            // `total AS (a * b)`
            c.paren();
            def.generated = true;
        } else if c.eat("AUTO_INCREMENT") || c.eat("IDENTITY") {
            c.paren();
            def.generated = true;
            def.nullable = Some(false);
            entry.not_sqlite = true;
        } else if c.eat("AUTOINCREMENT") {
            def.generated = true;
        } else if c.eat("COMMENT") {
            c.eat_sign("=");
            def.comment = c.text().unwrap_or_default();
        } else if c.eat("ON UPDATE") {
            c.expression();
        } else if c.eat("ON CONFLICT") {
            c.at += 1;
        } else if c.eat("COLLATE") {
            c.name();
        } else if c.eat("CHARACTER SET") || c.eat("CHARSET") || c.eat("AFTER") {
            c.at += 1;
        } else if tok.is_any(&["END", "ELSE"]) {
            break;
        } else if tok.kind == Kind::Hole {
            entry.hole = true;
            open = true;
            def.certain = false;
            c.at += 1;
        } else {
            // `DEFERRABLE INITIALLY DEFERRED`, `STORED`, `VISIBLE`, ...
            entry.strange |= !tok.is_any(QUIET_OPTIONS);
            if c.paren().is_none() {
                c.at += 1;
            }
            continue;
        }
        entry.is_sql |= c.at > from && tok.kind == Kind::Word && !tok.is_any(&["AS", "AFTER", "COMMENT"]);
    }
    if def.nullable.is_none() && !primary && !open {
        def.nullable = Some(true);
    }
}

/// Options of a column that change nothing the model holds.
const QUIET_OPTIONS: &[&str] = &[
    "ASC",
    "CLUSTERED",
    "COLUMN_FORMAT",
    "COMPRESSION",
    "DEFERRABLE",
    "DEFERRED",
    "DESC",
    "DISABLE",
    "DISTKEY",
    "ENABLE",
    "ENCODE",
    "ENFORCED",
    "FIRST",
    "FOR",
    "FOREIGN",
    "HIDDEN",
    "IMMEDIATE",
    "INHERIT",
    "INITIALLY",
    "INVISIBLE",
    "KEY",
    "NO",
    "NONCLUSTERED",
    "NOT",
    "PERSISTED",
    "REPLICATION",
    "ROW",
    "ROWGUIDCOL",
    "SORTKEY",
    "SPARSE",
    "START",
    "STORAGE",
    "STORED",
    "USING",
    "VALID",
    "VALIDATE",
    "VIRTUAL",
    "VISIBLE",
    "WITH",
];

/// What is said of a table that takes over more of another than its columns.
fn keys_of(like: &str) -> String {
    format!("it has the keys and checks of {like} too, which are not listed here")
}

/// One entry between the parentheses of a table; `None` when it is none.
pub(super) fn entry(c: &mut Cursor) -> Option<Entry> {
    let first = c.peek(0)?;
    if first.is("LIKE") && !c.knows_type(1) {
        c.at += 1;
        let table = c.name()?;
        let of_keys = ["ALL", "INDEXES", "CONSTRAINTS"];
        let mut options = c.rest().windows(2);
        return Some(Entry {
            with_keys: options.any(|pair| pair[0].is("INCLUDING") && pair[1].is_any(&of_keys)),
            hole: table.text.is_empty(),
            like: Some(table.text).filter(|t| !t.is_empty()),
            is_sql: c.done() || c.is_any(&["INCLUDING", "EXCLUDING"]),
            ..Entry::default()
        });
    }
    // Columns the database fills in SQL Server's and MariaDB's tables with a history.
    if c.eat("PERIOD FOR") {
        return Some(Entry::default());
    }
    if starts_key(c) {
        let holes = c.rest().iter().any(|t| t.kind == Kind::Hole);
        let keys: Vec<Key> = table_key(c).into_iter().collect();
        let unread = keys.is_empty();
        return Some(Entry {
            keys,
            is_sql: !unread,
            strange: unread,
            hole: holes,
            ..Entry::default()
        });
    }
    if first.kind == Kind::Hole && c.toks.len() == 1 {
        return Some(Entry {
            hole: true,
            ..Entry::default()
        });
    }
    column(c)
}

impl Reader {
    /// `CREATE ...`, behind the first word.
    pub(super) fn create(&mut self, mut c: Cursor, certain: bool) {
        let mut temporary = false;
        let mut replaces = false;
        let mut unique = false;
        let mut is_virtual = false;
        let mut with_owner = false;
        while let Some(t) = c.peek(0).filter(|t| !t.is_any(OBJECTS)) {
            temporary |= t.is_any(&["TEMP", "TEMPORARY"]);
            replaces |= t.is("REPLACE");
            unique |= t.is("UNIQUE");
            is_virtual |= t.is("VIRTUAL");
            // `CREATE DEFINER=`root`@`localhost` VIEW`
            with_owner |= t.is_any(&["DEFINER", "ALGORITHM"]);
            if !with_owner && !t.is_any(BEFORE_OBJECT) {
                return;
            }
            c.at += 1;
        }
        if c.eat("TABLE") {
            self.create_table(c, certain, temporary, replaces, is_virtual);
        } else if c.eat("VIEW") {
            self.create_view(c, certain && !temporary, temporary);
        } else if c.eat("INDEX") {
            self.create_index(c, certain, unique);
        } else if c.eat("TYPE") {
            self.create_type(c, certain);
        } else if c.eat("EXTENSION") {
            self.create_extension(c, certain);
        }
    }

    /// `CREATE EXTENSION [IF NOT EXISTS] vector [WITH] [SCHEMA s] [VERSION v]
    /// [CASCADE]`, behind the word `EXTENSION`.
    fn create_extension(&mut self, mut c: Cursor, certain: bool) {
        let all = lines(c.sql, c.toks);
        let sentence = !self.trusted && Style::of(&c) == Style::Sentence;
        c.eat("IF NOT EXISTS");
        let Some(name) = c.short_name().filter(|n| can_be_name(n) && !n.text.is_empty()) else {
            return;
        };
        let mut schema = String::new();
        loop {
            if c.eat("SCHEMA") {
                schema = c.short_name().map(|n| n.text).unwrap_or_default();
            } else if c.eat("VERSION") || c.eat("FROM") {
                c.at += 1;
            } else if !(c.eat("WITH") || c.eat("CASCADE")) {
                break;
            }
        }
        // "Create extension points for plugins"
        if sentence || !self.trusted && !(c.done() || c.is_any(&["END", "ELSE"])) {
            return;
        }
        self.not_sqlite = true;
        let op = SchemaOp::CreateExtension {
            name: name.text,
            schema,
        };
        self.add(op, all, certain && name.certain);
    }

    /// A view is no table, and neither is what is said about it later.
    fn create_view(&mut self, mut c: Cursor, certain: bool, temporary: bool) {
        c.eat("IF NOT EXISTS");
        let Some(name) = c.name() else { return };
        self.not_tables.insert(name.text.to_lowercase());
        // The names of its columns, and what the products write behind them.
        let query = c.toks[c.at..]
            .iter()
            .position(|t| t.is("AS"))
            .map(|at| Cursor { at: c.at + at, ..c });
        let Some(query) = query.filter(|query| starts_query(query) && can_be_name(&name) && !temporary) else {
            return;
        };
        let text = &c.sql[query.toks[query.at + 1].start..c.toks.last().map_or(0, |t| t.end)];
        let mut reads: Vec<String> = Vec::new();
        for (table, write) in sql_tables(text) {
            if !write && !reads.contains(&table) {
                reads.push(table);
            }
        }
        let view = SchemaOp::View { name: name.text, reads };
        self.add(view, lines(c.sql, c.toks), certain && name.certain);
    }

    fn create_table(&mut self, mut c: Cursor, certain: bool, temporary: bool, replaces: bool, is_virtual: bool) {
        let style = Style::of(&c);
        let all = lines(c.sql, c.toks);
        let if_missing = c.eat("IF NOT EXISTS");
        // SQLite takes a name in single quotes.
        let quoted = c.peek(0).filter(|t| t.kind == Kind::Text).copied();
        let name = match quoted {
            Some(t) if c.peek(1).is_some_and(|n| n.is_sign("(")) => {
                c.at += 1;
                Some(Name {
                    text: t.plain(c.sql),
                    certain: true,
                    quoted: true,
                })
            }
            _ => c.name(),
        };
        let Some(name) = name.filter(can_be_name) else { return };
        let short = name.text.rsplit('.').next().unwrap_or("");
        let schema = name.text.split('.').next().unwrap_or("").to_ascii_lowercase();
        let short_lived = short != name.text && matches!(schema.as_str(), "pg_temp" | "temp" | "tempdb");
        if temporary || short.starts_with('#') || short_lived {
            self.not_tables.insert(name.text.to_lowercase());
            return;
        }
        if c.eat("ON CLUSTER") {
            c.at += 1;
        }
        let mut table = TableDef {
            name: name.text.clone(),
            if_missing,
            ..TableDef::default()
        };
        let mut why: Vec<String> = Vec::new();
        let mut is_sql = true;
        if is_virtual {
            virtual_columns(&mut c, &mut table, &mut why);
        } else if c.is_sign("(") {
            if !c.closes() {
                // `"CREATE TABLE a ("`, and the program writes the rest.
                if self.trusted || style == Style::Upper {
                    let why = match name.text.is_empty() {
                        true => NO_NAME,
                        false => "its text ends before its columns do",
                    };
                    self.add(unread(&name.text, why), all, certain);
                }
                return;
            }
            let inner = c.paren().unwrap_or_default();
            is_sql = self.table_body(&c, inner, &mut table, &mut why, style);
        } else if c.eat("PARTITION OF") {
            table.includes.extend(c.name().map(|n| n.text));
            if let Some(inner) = c.paren() {
                for part in split(inner) {
                    let found = entry(&mut c.over(part));
                    table.keys.extend(found.into_iter().flat_map(|e| e.keys));
                }
            }
        } else if c.eat("LIKE") || c.eat("CLONE") || c.eat("SHALLOW CLONE") {
            let of = c.name().map(|n| n.text);
            why.extend(of.as_deref().map(keys_of));
            table.includes.extend(of);
        } else if c.eat("OF") {
            let of = c.name().map(|n| n.text).unwrap_or_default();
            why.push(format!("its columns come from the type {of}"));
        } else if c.peek(0).is_some_and(|t| t.kind == Kind::Hole) {
            why.push(AT_RUN_TIME.to_string());
        } else if !starts_query(&c) {
            // A title ("CREATE TABLE orders"), or a form no database has.
            if self.trusted {
                self.add(unread(&table.name, "CREATE TABLE without columns"), all, certain);
            }
            return;
        }
        let tail = c.peek(0).copied();
        self.table_options(&mut c, &mut table, &mut why);
        let tail_is_sql = tail.is_none_or(|t| t.is_any(TABLE_OPTIONS) || t.kind == Kind::Hole);
        is_sql |= tail.is_some_and(|t| t.is("ENGINE"));
        if !self.trusted && (!is_sql || !tail_is_sql && style != Style::Upper) {
            return;
        }
        if table.name.is_empty() {
            self.add(unread("", NO_NAME), all, certain);
            return;
        }
        self.not_tables.remove(&table.name.to_lowercase());
        let certain = certain && name.certain;
        for column in &table.columns {
            self.note_type(&column.data_type);
        }
        self.not_sqlite |= c.toks.iter().any(|t| t.is_sign("::"));
        let name = table.name.clone();
        if replaces {
            self.add(SchemaOp::DropTable { table: name.clone() }, all, certain);
        }
        self.add(SchemaOp::CreateTable(table), all, certain);
        why.dedup();
        for why in why {
            self.add(unread(&name, why), all, certain);
        }
    }

    /// Sees by the type of a column that the text is not for SQLite.
    pub(super) fn note_type(&mut self, data_type: &str) {
        let base = data_type.split(['(', '[', ' ']).next().unwrap_or("");
        self.not_sqlite |= NOT_SQLITE.iter().any(|t| base.eq_ignore_ascii_case(t));
    }

    /// The columns and keys between the parentheses. False when they do not look
    /// like any: "(see the docs)".
    fn table_body(
        &mut self,
        c: &Cursor,
        inner: &[Token],
        table: &mut TableDef,
        why: &mut Vec<String>,
        style: Style,
    ) -> bool {
        let mut body = c.over(inner);
        if starts_query(&body) {
            query_columns(&mut body, table);
            why.push(FROM_QUERY.to_string());
            return true;
        }
        let parts = split(inner);
        let (mut sql, mut names_only, mut hole) = (false, true, false);
        let mut not_read = 0usize;
        for part in &parts {
            let Some(found) = entry(&mut c.over(part)) else {
                not_read += 1;
                names_only = false;
                hole |= part.iter().any(|t| t.kind == Kind::Hole);
                continue;
            };
            sql |= found.is_sql;
            self.not_sqlite |= found.not_sqlite;
            hole |= found.hole;
            names_only &= found.column.as_ref().is_some_and(|d| d.data_type.is_empty()) && !found.strange;
            table.columns.extend(found.column);
            table.keys.extend(found.keys);
            if let Some(like) = found.like.as_ref().filter(|_| found.with_keys) {
                why.push(keys_of(like));
            }
            table.includes.extend(found.like);
        }
        if hole {
            why.push(AT_RUN_TIME.to_string());
        } else if not_read > 0 {
            why.push(format!("{not_read} of its {} entries are not understood", parts.len()));
        }
        open_primary(table);
        // SQLite needs no types; a list of words in small letters is a sentence.
        sql || hole && style != Style::Sentence
            || names_only && (style == Style::Upper || table.if_missing) && !parts.is_empty()
    }

    /// What stands behind the columns.
    fn table_options(&mut self, c: &mut Cursor, table: &mut TableDef, why: &mut Vec<String>) {
        while !c.done() {
            if c.is("COMMENT") {
                c.at += 1;
                c.eat_sign("=");
                table.comment = c.text().unwrap_or_default();
            } else if c.eat("ENGINE") {
                self.not_sqlite = true;
                c.eat_sign("=");
                let engine = c.peek(0).map_or("", |t| t.text);
                if engine.ends_with("MergeTree") {
                    // ClickHouse: null only when the type says so.
                    for column in &mut table.columns {
                        column.nullable = Some(column.data_type.contains("Nullable("));
                    }
                }
            } else if c.eat("INHERITS") {
                let parents = c.paren().unwrap_or_default();
                for part in split(parents) {
                    table.includes.extend(c.over(part).name().map(|n| n.text));
                }
            } else if starts_query(c) {
                query_columns(c, table);
                why.push(FROM_QUERY.to_string());
                return;
            } else if c.is_any(&["END", "ELSE"]) {
                return;
            } else if c.paren().is_none() {
                c.at += 1;
            }
        }
    }
}

const FROM_QUERY: &str = "its columns come from a query";

/// A primary key cannot be null, but SQLite allows it: open, when nothing is said.
fn open_primary(table: &mut TableDef) {
    let primary: Vec<String> = table
        .keys
        .iter()
        .filter(|k| k.kind == KeyKind::Primary)
        .flat_map(|k| k.columns.iter().map(|c| c.to_lowercase()))
        .collect();
    if primary.is_empty() {
        return;
    }
    for c in &mut table.columns {
        if c.nullable == Some(true) && primary.contains(&c.name.to_lowercase()) {
            c.nullable = None;
        }
    }
}

/// `AS SELECT`, `AS (WITH ...)`, or MySQL's `SELECT` without the `AS`.
fn starts_query(c: &Cursor) -> bool {
    let mut c = *c;
    let said = c.eat("AS");
    while c.eat_sign("(") {}
    c.is_any(&["SELECT", "TABLE", "VALUES", "EXECUTE"]) && (said || c.is("SELECT"))
        || c.is("WITH") && (said || c.peek(2).is_some_and(|t| t.is("AS")))
}

/// The columns of a query as far as their names are written: `a.id`, `x AS n`.
/// Their types are not known. Names in front of the query count alone.
fn query_columns(c: &mut Cursor, table: &mut TableDef) {
    if !table.columns.is_empty() {
        for column in table.columns.iter_mut().filter(|c| c.data_type.is_empty()) {
            column.certain = false;
            column.nullable = None;
        }
        return;
    }
    c.eat("AS");
    while c.eat_sign("(") {}
    if !c.eat("SELECT") {
        return;
    }
    c.eat("DISTINCT");
    let rest = c.rest();
    let mut depth = 0usize;
    let end = rest
        .iter()
        .position(|t| {
            match t.text {
                "(" if t.kind == Kind::Sign => depth += 1,
                ")" if t.kind == Kind::Sign => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && t.is("FROM")
        })
        .unwrap_or(rest.len());
    for part in split(&rest[..end]) {
        let named = part.len() > 2 && part[part.len() - 2].is("AS");
        let mut item = c.over(if named { &part[part.len() - 1..] } else { part });
        let Some(name) = item.short_name().filter(|n| item.done() && !n.text.is_empty()) else {
            continue;
        };
        table.columns.push(ColumnDef {
            name: name.text,
            line: part[0].line,
            ..ColumnDef::default()
        });
    }
}

/// `USING fts5(title, body, tokenize = 'porter')`. Only the modules whose
/// arguments are columns are read.
fn virtual_columns(c: &mut Cursor, table: &mut TableDef, why: &mut Vec<String>) {
    c.eat("USING");
    let module = c.short_name().map(|n| n.text).unwrap_or_default();
    let arguments = split(c.paren().unwrap_or_default());
    let known = ["fts3", "fts4", "fts5", "rtree", "rtree_i32", "vec0"];
    if !known.iter().any(|m| module.eq_ignore_ascii_case(m)) {
        why.push(format!("the columns of a virtual table ({module})"));
        return;
    }
    for part in arguments {
        if part.iter().any(|t| t.is_sign("=")) && !part[0].is_sign("+") {
            continue;
        }
        let mut item = c.over(part);
        item.eat_sign("+");
        let Some(name) = item.short_name().filter(|n| !n.text.is_empty()) else {
            continue;
        };
        let data_type = match module.to_ascii_lowercase().starts_with("fts") {
            true => String::new(),
            false => item.data_type().text,
        };
        table.columns.push(ColumnDef {
            name: name.text,
            data_type,
            certain: true,
            line: part[0].line,
            ..ColumnDef::default()
        });
    }
}
